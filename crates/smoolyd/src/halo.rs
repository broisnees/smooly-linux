//! The shake-to-locate overlay: a soft ring drawn over everything on a
//! `wlr-layer-shell` surface.
//!
//! The surface is deliberately tiny — a 256pt box anchored to the top-left of the
//! output and positioned with margins — rather than a fullscreen sheet. A fullscreen
//! ARGB buffer redrawn at 60fps is millions of pixel writes a frame for a ring that
//! occupies a hundredth of the screen; this way the whole effect costs about 65k
//! pixels a frame. The input region is empty, so clicks fall straight through.

use anyhow::{anyhow, Context, Result};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, Region},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry, delegate_shm,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_output, wl_shm, wl_surface},
    Connection, EventQueue, QueueHandle,
};

/// Side of the overlay square, in logical pixels. Must comfortably contain the ring
/// at the largest configured shake factor.
const BOX: i32 = 256;

struct State {
    registry_state: RegistryState,
    output_state: OutputState,
    shm: Shm,
    compositor: CompositorState,
    layer_shell: LayerShell,
    pool: SlotPool,
    layer: Option<LayerSurface>,
    /// Which output the current surface lives on, and where that output starts.
    on_output: Option<(wl_output::WlOutput, i32, i32)>,
    scale: i32,
    configured: bool,
}

pub struct Halo {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
}

impl Halo {
    pub fn new() -> Result<Halo> {
        let conn = Connection::connect_to_env().context("connecting to the Wayland display")?;
        let (globals, queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();

        let compositor = CompositorState::bind(&globals, &qh)
            .map_err(|e| anyhow!("wl_compositor unavailable: {e}"))?;
        let layer_shell = LayerShell::bind(&globals, &qh)
            .map_err(|e| anyhow!("this compositor has no wlr-layer-shell: {e}"))?;
        let shm = Shm::bind(&globals, &qh).map_err(|e| anyhow!("wl_shm unavailable: {e}"))?;
        // Enough for the box at up to 2x buffer scale.
        let pool = SlotPool::new((BOX * 2 * BOX * 2 * 4) as usize, &shm)?;

        let state = State {
            registry_state: RegistryState::new(&globals),
            output_state: OutputState::new(&globals, &qh),
            shm,
            compositor,
            layer_shell,
            pool,
            layer: None,
            on_output: None,
            scale: 1,
            configured: false,
        };
        let mut halo = Halo { conn, queue, state };
        // One roundtrip so the output list (and their logical geometry) is populated.
        halo.queue.roundtrip(&mut halo.state)?;
        Ok(halo)
    }

    /// The output containing a point in layout coordinates, with its origin.
    fn output_at(&self, x: f64, y: f64) -> Option<(wl_output::WlOutput, i32, i32, i32)> {
        for out in self.state.output_state.outputs() {
            let Some(info) = self.state.output_state.info(&out) else {
                continue;
            };
            let (ox, oy) = info.logical_position.unwrap_or((0, 0));
            let (w, h) = match info.logical_size {
                Some(s) => s,
                None => continue,
            };
            if x >= ox as f64 && x < (ox + w) as f64 && y >= oy as f64 && y < (oy + h) as f64 {
                return Some((out, ox, oy, info.scale_factor));
            }
        }
        None
    }

    /// Draw the ring centred on a point in layout coordinates.
    pub fn show(&mut self, x: f64, y: f64, scale: f64) -> Result<()> {
        let (output, ox, oy, buf_scale) = self
            .output_at(x, y)
            .ok_or_else(|| anyhow!("pointer is on no known output"))?;

        // Moving between monitors means a new surface: a layer surface belongs to one.
        let same = matches!(&self.state.on_output, Some((o, _, _)) if *o == output);
        if !same {
            self.destroy_surface();
        }

        let qh = self.queue.handle();
        if self.state.layer.is_none() {
            let surface = self.state.compositor.create_surface(&qh);
            // Empty input region: the overlay must never eat a click.
            let region = Region::new(&self.state.compositor)?;
            surface.set_input_region(Some(region.wl_region()));

            let layer = self.state.layer_shell.create_layer_surface(
                &qh,
                surface,
                Layer::Overlay,
                Some("smooly-halo"),
                Some(&output),
            );
            layer.set_anchor(Anchor::TOP | Anchor::LEFT);
            layer.set_size(BOX as u32, BOX as u32);
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.commit();

            self.state.layer = Some(layer);
            self.state.on_output = Some((output, ox, oy));
            self.state.scale = buf_scale.max(1);
            self.state.configured = false;
            // The compositor must configure us before a buffer may be attached.
            for _ in 0..20 {
                self.queue.roundtrip(&mut self.state)?;
                if self.state.configured {
                    break;
                }
            }
            if !self.state.configured {
                self.destroy_surface();
                return Err(anyhow!("layer surface was never configured"));
            }
        }

        let half = BOX / 2;
        let left = (x - ox as f64).round() as i32 - half;
        let top = (y - oy as f64).round() as i32 - half;
        let layer = self.state.layer.as_ref().unwrap();
        layer.set_margin(top, 0, 0, left);
        self.draw(scale)?;
        self.queue.flush()?;
        self.queue.dispatch_pending(&mut self.state)?;
        Ok(())
    }

    pub fn hide(&mut self) -> Result<()> {
        if self.state.layer.is_some() {
            self.destroy_surface();
            self.queue.flush()?;
            self.conn.roundtrip()?;
        }
        Ok(())
    }

    fn destroy_surface(&mut self) {
        self.state.layer = None; // LayerSurface destroys its wl_surface on drop
        self.state.on_output = None;
        self.state.configured = false;
    }

    fn draw(&mut self, scale: f64) -> Result<()> {
        let s = self.state.scale;
        let px = BOX * s;
        let stride = px * 4;
        let (buffer, canvas) =
            self.state
                .pool
                .create_buffer(px, px, stride, wl_shm::Format::Argb8888)?;
        paint_ring(canvas, px as usize, scale * s as f64, s as f64);

        let layer = self
            .state
            .layer
            .as_ref()
            .ok_or_else(|| anyhow!("no surface"))?;
        let surface = layer.wl_surface();
        surface.set_buffer_scale(s);
        surface.damage_buffer(0, 0, px, px);
        buffer.attach_to(surface)?;
        surface.commit();
        Ok(())
    }
}

/// A white ring with a dark halo behind it, so it reads on light *and* dark
/// backgrounds. Antialiased by sampling the distance field with a one-pixel ramp.
fn paint_ring(canvas: &mut [u8], px: usize, scale: f64, dpr: f64) {
    let c = px as f64 / 2.0;
    let radius = 14.0 * scale;
    let width = (4.0 + 2.0 * scale.min(4.0)) * dpr.max(1.0) / dpr; // stays ~constant in pt
    let alpha = ((scale / dpr - 1.0) / 1.9).clamp(0.0, 1.0);
    let feather = dpr.max(1.0);

    // A band's coverage at distance d from the centre.
    let band = |d: f64, r: f64, w: f64| -> f64 {
        let edge = (d - r).abs();
        let half = w / 2.0;
        if edge <= half - feather {
            1.0
        } else if edge >= half {
            0.0
        } else {
            (half - edge) / feather
        }
    };

    for (i, chunk) in canvas.chunks_exact_mut(4).enumerate() {
        let x = (i % px) as f64 + 0.5 - c;
        let y = (i / px) as f64 + 0.5 - c;
        let d = (x * x + y * y).sqrt();

        let shadow = band(d, radius + 2.0 * dpr, width + 4.0 * dpr) * 0.40 * alpha;
        let ring = band(d, radius, width) * 0.95 * alpha;

        // White ring OVER a black one, both premultiplied. Because the shadow is pure
        // black its premultiplied contribution is zero, so the colour channels are
        // just the ring's own coverage — which is also what keeps them <= alpha.
        let a = ring + shadow * (1.0 - ring);
        let v = (ring * 255.0).round() as u8;
        let av = (a * 255.0).round() as u8;
        chunk.copy_from_slice(&[v, v, v, av]); // little-endian ARGB8888 = B,G,R,A
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        self.scale = new_factor.max(1);
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for State {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.layer = None;
        self.on_output = None;
        self.configured = false;
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        _: LayerSurfaceConfigure,
        _: u32,
    ) {
        self.configured = true;
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState];
}

delegate_compositor!(State);
delegate_output!(State);
delegate_shm!(State);
delegate_layer!(State);
delegate_registry!(State);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hidden_ring_paints_nothing() {
        let px = 64;
        let mut canvas = vec![0u8; px * px * 4];
        paint_ring(&mut canvas, px, 1.0, 1.0);
        assert!(
            canvas.iter().all(|&b| b == 0),
            "scale 1.0 must be fully transparent"
        );
    }

    #[test]
    fn a_lit_ring_is_opaque_somewhere_and_transparent_at_the_centre() {
        let px = 256;
        let mut canvas = vec![0u8; px * px * 4];
        paint_ring(&mut canvas, px, 2.9, 1.0);
        let centre = (px / 2) * px + px / 2;
        assert_eq!(
            canvas[centre * 4 + 3],
            0,
            "the middle of the ring must stay see-through"
        );
        assert!(
            canvas.chunks_exact(4).any(|c| c[3] > 200),
            "the ring itself must be opaque"
        );
        // and nothing outside the box
        assert_eq!(canvas[3], 0, "corners stay transparent");
    }

    #[test]
    fn alpha_is_never_below_the_premultiplied_colour() {
        let px = 128;
        let mut canvas = vec![0u8; px * px * 4];
        paint_ring(&mut canvas, px, 2.5, 2.0);
        for c in canvas.chunks_exact(4) {
            assert!(
                c[0] <= c[3],
                "premultiplied channel {} exceeds alpha {}",
                c[0],
                c[3]
            );
        }
    }
}
