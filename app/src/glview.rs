//! Draws the solid (tri-dexel) stock on the graphics card: depth-tested, lit per pixel from the
//! normals the model keeps. Sits inside the egui viewport as a paint callback.

use crate::dexel::{ChunkMesh, VERTEX_FLOATS};
use crate::view::Camera;
use eframe::glow::{self, HasContext};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const VERT: &str = r#"#version 330 core
layout(location = 0) in vec3 aPos;
layout(location = 1) in vec3 aNormal;
layout(location = 2) in float aTag;
uniform vec3 uRight;
uniform vec3 uUp;
uniform vec3 uToward;
uniform vec3 uTarget;
uniform vec3 uScale;
out vec3 vNormal;
out float vTag;
void main() {
    vec3 v = aPos - uTarget;
    gl_Position = vec4(dot(uRight, v) * uScale.x, dot(uUp, v) * uScale.y, -dot(uToward, v) * uScale.z, 1.0);
    vNormal = vec3(dot(uRight, aNormal), dot(uUp, aNormal), dot(uToward, aNormal));
    vTag = aTag;
}
"#;

const FRAG: &str = r#"#version 330 core
in vec3 vNormal;
in float vTag;
uniform vec3 uStock;
uniform vec3 uCut;
out vec4 oColor;
void main() {
    vec3 n = normalize(vNormal);
    if (!gl_FrontFacing && n.z < 0.0) { n = -n; }
    vec3 key = normalize(vec3(-0.35, 0.55, 0.76));
    vec3 fill = normalize(vec3(0.6, -0.3, 0.5));
    float d = max(dot(n, key), 0.0);
    float f = max(dot(n, fill), 0.0);
    float cut = step(0.5, vTag);
    vec3 base = mix(uStock, uCut, cut);
    float spec = pow(max(dot(n, normalize(key + vec3(0.0, 0.0, 1.0))), 0.0), 40.0);
    vec3 c = base * (0.26 + 0.62 * d + 0.16 * f) + vec3(spec) * mix(0.05, 0.22, cut);
    oColor = vec4(c, 1.0);
}
"#;

struct Chunk {
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    count: i32,
}

#[derive(Default)]
struct Inner {
    program: Option<glow::Program>,
    failed: bool,
    /// The stock the blocks on the card belong to.
    stock: u64,
    chunks: HashMap<usize, Chunk>,
    /// Blocks waiting to be sent to the card.
    pending: Vec<ChunkMesh>,
    clear: bool,
}

/// What the callback needs to place the stock on screen.
#[derive(Clone, Copy)]
struct View {
    right: [f32; 3],
    up: [f32; 3],
    toward: [f32; 3],
    target: [f32; 3],
    scale: [f32; 3],
}

#[derive(Clone, Default)]
pub struct StockGl {
    inner: Arc<Mutex<Inner>>,
}

impl StockGl {
    /// Hand over the blocks of stock `id` that changed. Blocks of another stock are dropped first.
    pub fn update(&self, id: u64, meshes: Vec<ChunkMesh>) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.stock != id {
            g.stock = id;
            g.clear = true;
            g.pending.clear();
        }
        g.pending.extend(meshes);
    }

    /// Something went wrong setting up the drawing (old graphics driver).
    pub fn failed(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).failed
    }

    /// The shape to add to the viewport's painter. `reach`: how far from the camera's target
    /// anything drawn can be.
    pub fn paint(&self, rect: egui::Rect, cam: &Camera, reach: f64) -> egui::Shape {
        let (cy, sy) = (cam.yaw.cos(), cam.yaw.sin());
        let (cp, sp) = (cam.pitch.cos(), cam.pitch.sin());
        let f = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32];
        let view = View {
            right: f([cy, -sy, 0.0]),
            up: f([sy * sp, cy * sp, cp]),
            toward: f([-sy * cp, -cy * cp, sp]),
            target: f(cam.target),
            scale: f([cam.zoom * 2.0 / rect.width() as f64, cam.zoom * 2.0 / rect.height() as f64, 1.0 / reach.max(1e-6)]),
        };
        let inner = self.inner.clone();
        egui::Shape::Callback(egui::PaintCallback {
            rect,
            callback: Arc::new(eframe::egui_glow::CallbackFn::new(move |_info, painter| {
                let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                g.draw(painter.gl(), view);
            })),
        })
    }
}

impl Inner {
    fn draw(&mut self, gl: &glow::Context, view: View) {
        if self.failed {
            return;
        }
        unsafe {
            if self.program.is_none() {
                match build_program(gl) {
                    Ok(p) => self.program = Some(p),
                    Err(e) => {
                        eprintln!("solid stock view: {e}");
                        self.failed = true;
                        return;
                    }
                }
            }
            if self.clear {
                self.clear = false;
                for (_, c) in self.chunks.drain() {
                    gl.delete_vertex_array(c.vao);
                    gl.delete_buffer(c.vbo);
                }
            }
            for m in self.pending.drain(..) {
                if m.verts.is_empty() {
                    if let Some(c) = self.chunks.remove(&m.id) {
                        gl.delete_vertex_array(c.vao);
                        gl.delete_buffer(c.vbo);
                    }
                    continue;
                }
                let bytes = std::slice::from_raw_parts(m.verts.as_ptr() as *const u8, m.verts.len() * 4);
                let count = (m.verts.len() / VERTEX_FLOATS) as i32;
                if let Some(c) = self.chunks.get_mut(&m.id) {
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(c.vbo));
                    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::DYNAMIC_DRAW);
                    c.count = count;
                    continue;
                }
                let (Ok(vao), Ok(vbo)) = (gl.create_vertex_array(), gl.create_buffer()) else { continue };
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::DYNAMIC_DRAW);
                let stride = (VERTEX_FLOATS * 4) as i32;
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, stride, 12);
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 1, glow::FLOAT, false, stride, 24);
                self.chunks.insert(m.id, Chunk { vao, vbo, count });
            }
            let Some(program) = self.program else { return };
            gl.use_program(Some(program));
            let set = |name: &str, v: [f32; 3]| {
                let loc = gl.get_uniform_location(program, name);
                gl.uniform_3_f32(loc.as_ref(), v[0], v[1], v[2]);
            };
            set("uRight", view.right);
            set("uUp", view.up);
            set("uToward", view.toward);
            set("uTarget", view.target);
            set("uScale", view.scale);
            let rgb = |c: egui::Color32| [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0];
            set("uStock", rgb(crate::view::STOCK_COLOR));
            set("uCut", rgb(crate::view::CUT_STOCK_COLOR));
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.depth_mask(true);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::BLEND);
            gl.disable(glow::CULL_FACE);
            for c in self.chunks.values() {
                gl.bind_vertex_array(Some(c.vao));
                gl.draw_arrays(glow::TRIANGLES, 0, c.count);
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.use_program(None);
            gl.disable(glow::DEPTH_TEST);
            gl.enable(glow::BLEND);
        }
    }
}

unsafe fn build_program(gl: &glow::Context) -> Result<glow::Program, String> {
    let program = gl.create_program()?;
    let mut shaders = vec![];
    for (kind, src) in [(glow::VERTEX_SHADER, VERT), (glow::FRAGMENT_SHADER, FRAG)] {
        let s = gl.create_shader(kind)?;
        gl.shader_source(s, src);
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            return Err(gl.get_shader_info_log(s));
        }
        gl.attach_shader(program, s);
        shaders.push(s);
    }
    gl.link_program(program);
    if !gl.get_program_link_status(program) {
        return Err(gl.get_program_info_log(program));
    }
    for s in shaders {
        gl.detach_shader(program, s);
        gl.delete_shader(s);
    }
    Ok(program)
}
