//! The main window: machining browser, operation parameters, 3D view, simulation and G-code.

use crate::data::{self, MATERIALS};
use crate::geom::{self, Grid, Mesh};
use crate::model::*;
use crate::sim::{Model, Player, Quality, Step};
use crate::toolpath::{self, Context, MoveKind, Toolpath};
use crate::view::{self, Camera, LineBatch, Projector};
use egui::{Color32, RichText, Sense, Ui};
use std::path::PathBuf;
use std::time::Instant;

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Program,
    Tools,
    Setup,
    Regions,
}

#[derive(PartialEq, Clone, Copy)]
enum PathShow {
    Selected,
    All,
    None,
}

struct Sim {
    player: Player,
    order: Vec<usize>,
    playing: bool,
}

/// What sets the pace of the simulation playback.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SimMode {
    /// The programmed feeds, times a speed factor (1 = as slow as the real cut).
    CutSpeed,
    /// A number of toolpath moves per display update.
    Moves,
    /// A length of tool travel per display update.
    Distance,
}

pub struct CamApp {
    job: Job,
    part: Option<Mesh>,
    part_map: Option<Grid>,
    paths: Vec<Option<Toolpath>>,
    selected: Option<usize>,
    sel_tool: usize,
    sel_region: Option<usize>,
    tab: Tab,
    cam: Camera,
    fitted: bool,
    sim: Option<Sim>,
    /// Playback: speed factor of the real cutting speed (0.1 to 100), moves or mm per display update.
    sim_speed: f64,
    sim_mode: SimMode,
    sim_moves: f64,
    sim_dist: f64,
    sim_quality: Quality,
    sim_model: Model,
    stock_gl: crate::glview::StockGl,
    show_part: bool,
    show_stock: bool,
    show_sim: bool,
    path_show: PathShow,
    gcode: String,
    show_gcode: bool,
    dia_min: f64,
    dia_max: f64,
    hover_region: Option<usize>,
    status: String,
    screenshot: Option<PathBuf>,
    frames: u32,
    shot_sent: bool,
    lib_pick: usize,
}

impl CamApp {
    pub fn new(screenshot: Option<PathBuf>) -> CamApp {
        let job = data::starter_job(Units::Inch);
        let part = data::sample_mesh();
        let mut app = CamApp {
            paths: vec![None; job.ops.len()],
            job,
            part: Some(part),
            part_map: None,
            selected: Some(4),
            sel_tool: 0,
            sel_region: Some(0),
            tab: Tab::Program,
            cam: Camera::iso(),
            fitted: false,
            sim: None,
            sim_speed: 10.0,
            sim_mode: SimMode::CutSpeed,
            sim_moves: 5.0,
            sim_dist: 5.0,
            sim_quality: Quality::Standard,
            sim_model: Model::TriDexel,
            stock_gl: Default::default(),
            show_part: true,
            show_stock: true,
            show_sim: true,
            path_show: PathShow::Selected,
            gcode: String::new(),
            show_gcode: false,
            dia_min: 6.0,
            dia_max: 6.0,
            hover_region: None,
            status: String::new(),
            screenshot,
            frames: 0,
            shot_sent: false,
            lib_pick: 0,
        };
        app.generate_all();
        if std::env::var("ZCAM_SIM").as_deref() == Ok("zmap") {
            app.sim_model = Model::ZMap;
        }
        match std::env::var("ZCAM_QUALITY").as_deref() {
            Ok("medium") => app.sim_quality = Quality::Medium,
            Ok("fine") => app.sim_quality = Quality::Fine,
            Ok("superfine") => app.sim_quality = Quality::SuperFine,
            _ => {}
        }
        app.simulate_to_end();
        match std::env::var("ZCAM_VIEW").as_deref() {
            Ok("top") => {
                app.cam.yaw = 0.0;
                app.cam.pitch = std::f64::consts::FRAC_PI_2;
            }
            Ok("gcode") => app.post(),
            Ok("drill") => app.selected = Some(3),
            _ => {}
        }
        app
    }

    fn ensure_part_map(&mut self) {
        if self.part_map.is_none() {
            if let Some(p) = &self.part {
                self.part_map = Some(toolpath::part_map(&self.job, p));
            }
        }
    }

    fn generate(&mut self, i: usize) {
        self.ensure_part_map();
        let t0 = Instant::now();
        let ctx = Context { job: &self.job, part_map: self.part_map.as_ref(), part_mesh: self.part.as_ref() };
        let tp = toolpath::generate(&ctx, &self.job.ops[i]);
        self.status = format!(
            "{}: {} moves in {:.0} ms{}",
            self.job.ops[i].name,
            tp.moves.len(),
            t0.elapsed().as_secs_f64() * 1000.0,
            tp.warnings.first().map(|w| format!(" — {}", w)).unwrap_or_default()
        );
        self.paths.resize(self.job.ops.len(), None);
        self.paths[i] = Some(tp);
        self.sim = None;
    }

    fn generate_all(&mut self) {
        self.ensure_part_map();
        let t0 = Instant::now();
        self.paths.resize(self.job.ops.len(), None);
        let ctx = Context { job: &self.job, part_map: self.part_map.as_ref(), part_mesh: self.part.as_ref() };
        let res: Vec<Toolpath> = {
            use rayon::prelude::*;
            self.job.ops.par_iter().map(|op| toolpath::generate(&ctx, op)).collect()
        };
        // The operations that are switched on machine the stock in order: each one travels low
        // over what the ones before it removed.
        let (mut on, off): (Vec<(usize, Toolpath)>, Vec<(usize, Toolpath)>) = res.into_iter().enumerate().partition(|(i, _)| self.job.ops[*i].enabled);
        toolpath::lower_links(&self.job, self.part_map.as_ref(), &mut on, &|_| false);
        let total: usize = on.iter().chain(&off).map(|(_, t)| t.moves.len()).sum();
        for (i, t) in on.into_iter().chain(off) {
            self.paths[i] = Some(t);
        }
        self.status = format!("Generated {} operations ({} moves) in {:.0} ms", self.job.ops.len(), total, t0.elapsed().as_secs_f64() * 1000.0);
        self.sim = None;
    }

    fn invalidate_all(&mut self) {
        self.part_map = None;
        for p in self.paths.iter_mut() {
            *p = None;
        }
        self.sim = None;
    }

    fn sim_order(&self) -> Vec<usize> {
        (0..self.job.ops.len())
            .filter(|&i| self.job.ops[i].enabled && self.paths.get(i).and_then(|p| p.as_ref()).is_some())
            .collect()
    }

    fn start_sim(&mut self) {
        let order = self.sim_order();
        self.sim = Some(Sim { player: Player::with_model(&self.job, self.sim_quality, self.sim_model), order, playing: true });
    }

    fn simulate_to_end(&mut self) {
        let t0 = Instant::now();
        self.start_sim();
        self.step_sim(Step::ToEnd);
        if let Some(s) = self.sim.as_mut() {
            s.playing = false;
        }
        self.status = format!("{} — simulated in {:.0} ms", self.status, t0.elapsed().as_secs_f64() * 1000.0);
    }

    /// Advance the simulation by a time, a number of moves or a distance.
    fn step_sim(&mut self, step: Step) {
        let Some(sim) = self.sim.as_mut() else { return };
        let paths: Vec<(usize, &Toolpath)> = sim.order.iter().filter_map(|&i| self.paths.get(i).and_then(|p| p.as_ref()).map(|p| (i, p))).collect();
        sim.player.advance(&self.job, &paths, step);
        if sim.player.done {
            sim.playing = false;
        }
    }

    /// Generate everything and return the G-code (used by the command-line export).
    pub fn gcode_text(&mut self, post: Option<PostKind>) -> String {
        if let Some(p) = post {
            self.job.post = p;
        }
        self.generate_all();
        self.post();
        self.gcode.clone()
    }

    fn post(&mut self) {
        let order: Vec<(usize, Toolpath)> = self
            .sim_order()
            .into_iter()
            .filter_map(|i| self.paths[i].clone().map(|p| (i, p)))
            .collect();
        self.gcode = crate::post::post(&self.job, &order);
        self.show_gcode = true;
        self.status = format!("Posted {} lines of G-code for {}", self.gcode.lines().count(), self.job.post.label());
    }

    fn import_stl(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("STL model", &["stl"]).pick_file() else { return };
        match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| Mesh::load_stl(&b)) {
            Ok(m) => {
                let pad = 2.0;
                self.job.stock = Stock {
                    min: [m.min[0] as f64 - pad, m.min[1] as f64 - pad, m.min[2] as f64],
                    size: [
                        (m.max[0] - m.min[0]) as f64 + 2.0 * pad,
                        (m.max[1] - m.min[1]) as f64 + 2.0 * pad,
                        (m.max[2] - m.min[2]) as f64 + 1.0,
                    ],
                };
                let top = self.job.stock.top();
                for op in self.job.ops.iter_mut() {
                    if op.kind.uses_part() {
                        op.top_z = top;
                        op.depth = m.min[2] as f64;
                    }
                    if op.kind == OpKind::Facing {
                        op.top_z = top;
                    }
                }
                self.status = format!("Loaded {} triangles from {}", m.tris.len(), path.display());
                self.job.part_path = Some(path.display().to_string());
                self.part = Some(m);
                self.invalidate_all();
                self.fitted = false;
            }
            Err(e) => self.status = format!("Could not read the model: {}", e),
        }
    }

    fn save_job(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("Job", &["camjob"]).set_file_name("job.camjob").save_file() else { return };
        match serde_json::to_string_pretty(&self.job).map_err(|e| e.to_string()).and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string())) {
            Ok(()) => self.status = format!("Saved {}", path.display()),
            Err(e) => self.status = format!("Could not save: {}", e),
        }
    }

    fn open_job(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("Job", &["camjob"]).pick_file() else { return };
        let res: Result<Job, String> = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| serde_json::from_str(&s).map_err(|e| e.to_string()));
        match res {
            Ok(j) => {
                self.part = match &j.part_path {
                    Some(p) => std::fs::read(p).ok().and_then(|b| Mesh::load_stl(&b).ok()),
                    None => Some(data::sample_mesh()),
                };
                self.job = j;
                self.paths = vec![None; self.job.ops.len()];
                self.selected = if self.job.ops.is_empty() { None } else { Some(0) };
                self.invalidate_all();
                self.fitted = false;
                self.status = format!("Opened {}", path.display());
            }
            Err(e) => self.status = format!("Could not open: {}", e),
        }
    }

    fn save_gcode(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("G-code", &["nc", "tap", "gcode", "txt"]).set_file_name("program.nc").save_file() else { return };
        match std::fs::write(&path, &self.gcode) {
            Ok(()) => self.status = format!("Saved G-code to {}", path.display()),
            Err(e) => self.status = format!("Could not save: {}", e),
        }
    }
}

// ----------------------------------------------------------------------------- widgets

fn len_edit(ui: &mut Ui, v: &mut f64, u: Units) -> bool {
    let mut d = *v / u.factor();
    let r = ui.add(egui::DragValue::new(&mut d).speed(if u == Units::Inch { 0.005 } else { 0.1 }).max_decimals(4).suffix(u.len_suffix()));
    if r.changed() {
        *v = d * u.factor();
    }
    r.changed()
}

fn feed_edit(ui: &mut Ui, v: &mut f64, u: Units) -> bool {
    let mut d = *v / u.factor();
    let r = ui.add(egui::DragValue::new(&mut d).speed(1.0).range(0.0..=1.0e6).max_decimals(1).suffix(u.feed_suffix()));
    if r.changed() {
        *v = d * u.factor();
    }
    r.changed()
}

fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> bool) -> bool {
    let mut changed = false;
    let diag = crate::icons::for_label(label);
    let text = if diag.is_some() { RichText::new(label).underline() } else { RichText::new(label) };
    let r = ui.label(text);
    if let Some(d) = diag {
        let band = egui::Rect::from_min_max(r.rect.min, egui::pos2(ui.max_rect().right() + 400.0, r.rect.max.y));
        if ui.rect_contains_pointer(band) {
            ui.ctx().data_mut(|m| m.insert_temp(egui::Id::unique(DIAG_KEY), d));
        }
    }
    changed |= add(ui);
    ui.end_row();
    changed
}

/// Where the setting under the mouse is remembered between frames.
const DIAG_KEY: &str = "zcam-diagram-hover";

fn fmt_time(s: f64) -> String {
    let s = s.round() as u64;
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else {
        format!("{}m {:02}s", s / 60, s % 60)
    }
}

impl eframe::App for CamApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.frames += 1;
        if let Some(path) = self.screenshot.clone() {
            ctx.request_repaint();
            if self.frames >= 120 && !self.shot_sent {
                self.shot_sent = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.size;
                    let mut buf = Vec::with_capacity(w * h * 4);
                    for p in &img.pixels {
                        buf.extend_from_slice(&[p.r(), p.g(), p.b(), 255]);
                    }
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let res = image::save_buffer(&path, &buf, w as u32, h as u32, image::ColorType::Rgba8);
                    if let Err(e) = res {
                        eprintln!("screenshot failed: {e}");
                        std::process::exit(1);
                    }
                    std::process::exit(0);
                })));
            }
            if self.frames > 600 {
                eprintln!("screenshot timed out");
                std::process::exit(2);
            }
        }

        if std::env::var("ZCAM_VIEW").as_deref() == Ok("sheet") {
            // A check page with every icon and diagram.
            egui::CentralPanel::default_margins().show(ui, |ui| {
                egui::Grid::new("icons").show(ui, |ui| {
                    for (n, k) in OpKind::ALL.iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.set_width(84.0);
                            crate::icons::op_icon(ui, *k, 40.0);
                            ui.label(RichText::new(k.label()).size(9.0));
                        });
                        if n % 16 == 15 {
                            ui.end_row();
                        }
                    }
                });
                let op = data::default_op(OpKind::Pocket, &self.job);
                let vals = crate::icons::Values { op: Some(&op), tool: self.job.tools.get(op.tool), units: self.job.units, clearance: self.job.clearance };
                egui::Grid::new("sheet").show(ui, |ui| {
                    for (n, d) in crate::icons::ALL.iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.set_width(232.0);
                            crate::icons::diagram(ui, *d, &vals, 118.0);
                        });
                        if n % 6 == 5 {
                            ui.end_row();
                        }
                    }
                });
            });
            return;
        }
        // The solid stock needs the graphics card: without it, back to the height map.
        if self.sim_model == Model::TriDexel && self.stock_gl.failed() {
            self.sim_model = Model::ZMap;
            if self.sim.is_some() {
                self.simulate_to_end();
            }
            self.status = "The solid stock view is not supported by this graphics driver: using the height map".into();
        }
        // Simulation playback.
        if self.sim.as_ref().map(|s| s.playing).unwrap_or(false) {
            // Real time: the frame time, times the chosen factor of the actual cutting speed.
            let dt = ctx.input(|i| i.stable_dt).min(0.1) as f64;
            let step = match self.sim_mode {
                SimMode::CutSpeed => Step::Seconds(dt * self.sim_speed),
                SimMode::Moves => Step::Moves(self.sim_moves.round().max(1.0)),
                SimMode::Distance => Step::Distance(self.sim_dist),
            };
            self.step_sim(step);
            ctx.request_repaint();
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.bottom_bar(ui));
        egui::Panel::left("browser").resizable(true).default_size(330.0).min_size(280.0).show(ui, |ui| self.browser(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));

        if self.show_gcode {
            let mut open = true;
            let mut save = false;
            egui::Window::new("G-code").open(&mut open).default_size([460.0, 520.0]).show(&ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Save G-code…").clicked() {
                        save = true;
                    }
                    ui.label(format!("{} lines • {}", self.gcode.lines().count(), self.job.post.label()));
                });
                ui.separator();
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                    let text: String = self.gcode.lines().take(4000).collect::<Vec<_>>().join("\n");
                    ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0)).wrap_mode(egui::TextWrapMode::Extend));
                    if self.gcode.lines().count() > 4000 {
                        ui.label("… (save the file to see everything)");
                    }
                });
            });
            if save {
                self.save_gcode();
            }
            self.show_gcode = open;
        }
    }
}

impl CamApp {
    fn menu_bar(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New sample job").clicked() {
                    self.job = data::sample_job();
                    self.part = Some(data::sample_mesh());
                    self.paths = vec![None; self.job.ops.len()];
                    self.invalidate_all();
                    self.generate_all();
                    self.fitted = false;
                    ui.close();
                }
                if ui.button("Open job…").clicked() {
                    self.open_job();
                    ui.close();
                }
                if ui.button("Save job…").clicked() {
                    self.save_job();
                    ui.close();
                }
                ui.separator();
                if ui.button("Import part (STL)…").clicked() {
                    self.import_stl();
                    ui.close();
                }
                if ui.button("Post G-code…").clicked() {
                    self.post();
                    ui.close();
                }
                ui.separator();
                if ui.button("Rhino plug-in…").on_hover_text("Open the folder with the ZCAM plug-in for Rhino 8").clicked() {
                    let dir = rhino_plugin_folder();
                    match std::process::Command::new("explorer").arg(&dir).spawn() {
                        Ok(_) => self.status = format!("Rhino plug-in: drag the .yak file from {} onto Rhino 8", dir.display()),
                        Err(e) => self.status = format!("Rhino plug-in is in {} ({})", dir.display(), e),
                    }
                    ui.close();
                }
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.show_part, "Part");
                ui.checkbox(&mut self.show_stock, "Stock box");
                ui.checkbox(&mut self.show_sim, "Simulated stock");
                ui.separator();
                ui.radio_value(&mut self.path_show, PathShow::Selected, "Toolpath: selected operation");
                ui.radio_value(&mut self.path_show, PathShow::All, "Toolpath: all operations");
                ui.radio_value(&mut self.path_show, PathShow::None, "Toolpath: hidden");
            });
            ui.separator();
            if ui.button("Generate all").on_hover_text("Make the cutting paths of every operation").clicked() {
                self.generate_all();
            }
            if ui.button("Simulate").on_hover_text("Watch the tool cut the stock").clicked() {
                if self.paths.iter().any(|p| p.is_none()) {
                    self.generate_all();
                }
                self.start_sim();
            }
            if ui.button("Final result").clicked() {
                if self.paths.iter().any(|p| p.is_none()) {
                    self.generate_all();
                }
                self.simulate_to_end();
            }
            if ui.button("Post G-code").clicked() {
                if self.paths.iter().any(|p| p.is_none()) {
                    self.generate_all();
                }
                self.post();
            }
        });
    }

    fn bottom_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let secs: f64 = self.sim_order().iter().filter_map(|&i| self.paths[i].as_ref()).map(|p| p.seconds).sum();
            let elapsed = self.sim.as_ref().map(|s| if s.player.done { secs } else { s.player.elapsed.min(secs) }).unwrap_or(0.0);
            let playing = self.sim.as_ref().map(|s| s.playing).unwrap_or(false);
            if ui.button(if playing { "Pause" } else { "Play" }).on_hover_text("Play / pause the simulation").clicked() {
                match self.sim.as_mut() {
                    Some(s) if !s.player.done => s.playing = !s.playing,
                    _ => self.start_sim(),
                }
            }
            if ui.button("Restart").on_hover_text("Restart the simulation").clicked() {
                self.start_sim();
                if let Some(s) = self.sim.as_mut() {
                    s.playing = false;
                }
            }
            if ui.button("To end").on_hover_text("Finish the simulation at once").clicked() {
                if self.sim.is_none() {
                    self.start_sim();
                }
                self.step_sim(Step::ToEnd);
            }
            egui::ComboBox::from_id_salt("simmode")
                .width(118.0)
                .selected_text(match self.sim_mode {
                    SimMode::CutSpeed => "By cut speed",
                    SimMode::Moves => "By moves",
                    SimMode::Distance => "By distance",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.sim_mode, SimMode::CutSpeed, "By cut speed").on_hover_text("Plays at the programmed feeds: 1× is as slow as the real cut");
                    ui.selectable_value(&mut self.sim_mode, SimMode::Moves, "By moves").on_hover_text("Each display update advances a number of toolpath moves");
                    ui.selectable_value(&mut self.sim_mode, SimMode::Distance, "By distance").on_hover_text("Each display update advances a length of tool travel");
                });
            let u = self.job.units;
            match self.sim_mode {
                SimMode::CutSpeed => ui.add(egui::Slider::new(&mut self.sim_speed, 0.1..=100.0).logarithmic(true).max_decimals(1).suffix("× cut speed")),
                SimMode::Moves => ui.add(egui::Slider::new(&mut self.sim_moves, 1.0..=500.0).logarithmic(true).max_decimals(0).suffix(" moves / update")),
                SimMode::Distance => ui.add(
                    egui::Slider::new(&mut self.sim_dist, 0.1..=250.0)
                        .logarithmic(true)
                        .custom_formatter(move |v, _| data::fmt_num(v / u.factor()))
                        .custom_parser(move |s| s.trim().parse::<f64>().ok().map(|v| v * u.factor()))
                        .suffix(format!("{} / update", u.len_suffix())),
                ),
            };
            ui.label("Model");
            let mut m = self.sim_model;
            egui::ComboBox::from_id_salt("simm").width(118.0).selected_text(m.label()).show_ui(ui, |ui| {
                ui.selectable_value(&mut m, Model::ZMap, Model::ZMap.label()).on_hover_text("One height per grid cell: quick, but cannot show undercuts or what is below a floor");
                ui.selectable_value(&mut m, Model::TriDexel, Model::TriDexel.label()).on_hover_text("Solid stock: shows undercuts (T-slot cutters) and holes that go right through, with crisp walls");
            });
            if m != self.sim_model {
                self.sim_model = m;
                if self.sim.is_some() {
                    self.simulate_to_end();
                }
            }
            let mut q = self.sim_quality;
            egui::ComboBox::from_id_salt("simq").width(84.0).selected_text(q.label()).show_ui(ui, |ui| {
                for k in Quality::ALL {
                    ui.selectable_value(&mut q, k, k.label()).on_hover_text("Finer stock model: sharper walls and detail, slower to simulate");
                }
            });
            if q != self.sim_quality {
                self.sim_quality = q;
                if self.sim.is_some() {
                    self.simulate_to_end();
                }
            }
            let frac = if secs > 0.0 { (elapsed / secs) as f32 } else { 0.0 };
            ui.add(egui::ProgressBar::new(frac).desired_width(120.0).show_percentage());
            ui.label(format!("{} of {}", fmt_time(elapsed), fmt_time(secs)));
            ui.separator();
            ui.label(RichText::new(&self.status).weak());
        });
    }

    fn browser(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.heading("Machining Browser");
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Program, "Program");
            ui.selectable_value(&mut self.tab, Tab::Tools, "Tools");
            ui.selectable_value(&mut self.tab, Tab::Setup, "Setup");
            ui.selectable_value(&mut self.tab, Tab::Regions, "Regions");
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.tab {
            Tab::Program => self.program_tab(ui),
            Tab::Tools => self.tools_tab(ui),
            Tab::Setup => self.setup_tab(ui),
            Tab::Regions => self.regions_tab(ui),
        });
    }

    fn program_tab(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.menu_button("+ Add operation", |ui| {
                for group in ["2½ Axis", "Hole", "3 Axis"] {
                    ui.label(RichText::new(group).strong());
                    for k in OpKind::ALL.iter().filter(|k| k.group() == group) {
                        let clicked = ui
                            .horizontal(|ui| {
                                crate::icons::op_icon(ui, *k, 22.0);
                                ui.button(k.label()).clicked()
                            })
                            .inner;
                        if clicked {
                            let mut op = data::default_op(*k, &self.job);
                            if k.uses_regions() && !self.job.regions.is_empty() {
                                op.regions = vec![self.sel_region.unwrap_or(0).min(self.job.regions.len() - 1)];
                            }
                            self.job.ops.push(op);
                            self.paths.push(None);
                            self.selected = Some(self.job.ops.len() - 1);
                            ui.close();
                        }
                    }
                }
            });
            if let Some(i) = self.selected {
                if ui.small_button("Up").on_hover_text("Move up").clicked() && i > 0 {
                    self.job.ops.swap(i, i - 1);
                    self.paths.swap(i, i - 1);
                    self.selected = Some(i - 1);
                    self.sim = None;
                }
                let i = self.selected.unwrap();
                if ui.small_button("Down").on_hover_text("Move down").clicked() && i + 1 < self.job.ops.len() {
                    self.job.ops.swap(i, i + 1);
                    self.paths.swap(i, i + 1);
                    self.selected = Some(i + 1);
                    self.sim = None;
                }
                let i = self.selected.unwrap();
                if ui.small_button("Copy").on_hover_text("Duplicate").clicked() {
                    let op = self.job.ops[i].clone();
                    self.job.ops.insert(i + 1, op);
                    self.paths.insert(i + 1, None);
                    self.selected = Some(i + 1);
                }
                let i = self.selected.unwrap();
                if ui.small_button("Delete").on_hover_text("Delete").clicked() {
                    self.job.ops.remove(i);
                    self.paths.remove(i);
                    self.selected = if self.job.ops.is_empty() { None } else { Some(i.min(self.job.ops.len() - 1)) };
                    self.sim = None;
                }
            }
        });
        ui.add_space(4.0);
        let mut select = None;
        let mut toggled = false;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Setup 1").strong());
            for (i, op) in self.job.ops.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    toggled |= ui.checkbox(&mut op.enabled, "").changed();
                    let tool = self.job.tools.get(op.tool).map(|t| t.name.as_str()).unwrap_or("?");
                    let state = match self.paths.get(i).and_then(|p| p.as_ref()) {
                        Some(p) if p.moves.is_empty() => " (empty)",
                        Some(_) => "",
                        None => " (not generated)",
                    };
                    crate::icons::op_icon(ui, op.kind, 18.0).on_hover_text(op.kind.label());
                    let text = format!("{}. {}{}", i + 1, op.name, state);
                    if ui.selectable_label(self.selected == Some(i), text).on_hover_text(format!("{} • {}", op.kind.label(), tool)).clicked() {
                        select = Some(i);
                    }
                });
            }
            if self.job.ops.is_empty() {
                ui.label("No operations yet — add one above.");
            }
        });
        if toggled {
            self.sim = None;
        }
        if let Some(i) = select {
            self.selected = Some(i);
        }
        ui.add_space(6.0);
        if let Some(i) = self.selected.filter(|&i| i < self.job.ops.len()) {
            self.op_editor(ui, i);
        }
    }

    fn op_editor(&mut self, ui: &mut Ui, i: usize) {
        let u = self.job.units;
        let mut changed = false;
        let mut regen = false;
        let mut feeds = false;
        let kind = self.job.ops[i].kind;
        ui.horizontal(|ui| {
            crate::icons::op_icon(ui, kind, 34.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("{} parameters", kind.label())).strong().size(15.0));
                ui.label(RichText::new(kind.group()).weak());
            });
        });
        {
            let hovered: Option<crate::icons::Diagram> = ui.ctx().data_mut(|m| m.remove_temp(egui::Id::unique(DIAG_KEY)));
            let d = hovered.unwrap_or_else(|| crate::icons::overview_for(kind));
            let op = &self.job.ops[i];
            let vals = crate::icons::Values { op: Some(op), tool: self.job.tools.get(op.tool), units: u, clearance: self.job.clearance };
            crate::icons::diagram(ui, d, &vals, 150.0);
            ui.label(RichText::new("Point at an underlined setting to see its diagram.").weak().italics().size(11.0));
            if hovered.is_some() {
                ui.ctx().request_repaint();
            }
        }
        {
            let op = &mut self.job.ops[i];
            ui.horizontal(|ui| {
                ui.label("Name");
                changed |= ui.text_edit_singleline(&mut op.name).changed();
            });
        }
        egui::CollapsingHeader::new("Tool").default_open(true).show(ui, |ui| {
            let op = &mut self.job.ops[i];
            let cur = self.job.tools.get(op.tool).map(|t| format!("T{} {}", t.number, t.name)).unwrap_or_default();
            egui::ComboBox::from_id_salt("optool").selected_text(cur).width(220.0).show_ui(ui, |ui| {
                for (k, t) in self.job.tools.iter().enumerate() {
                    if ui.selectable_value(&mut op.tool, k, format!("T{} {}", t.number, t.name)).changed() {
                        changed = true;
                        feeds = true;
                    }
                }
            });
            if kind.uses_ref_tool() {
                ui.label("Previous (larger) tool:");
                let cur = self.job.tools.get(op.ref_tool).map(|t| format!("T{} {}", t.number, t.name)).unwrap_or_default();
                egui::ComboBox::from_id_salt("reftool").selected_text(cur).width(220.0).show_ui(ui, |ui| {
                    for (k, t) in self.job.tools.iter().enumerate() {
                        changed |= ui.selectable_value(&mut op.ref_tool, k, format!("T{} {}", t.number, t.name)).changed();
                    }
                });
            }
        });
        egui::CollapsingHeader::new("Feeds & Speeds").default_open(true).show(ui, |ui| {
            let op = &mut self.job.ops[i];
            egui::Grid::new("feeds").num_columns(2).show(ui, |ui| {
                changed |= row(ui, "Spindle speed", |ui| ui.add(egui::DragValue::new(&mut op.spindle).speed(10.0).range(0.0..=100000.0).suffix(" RPM")).changed());
                changed |= row(ui, "Cut feed", |ui| feed_edit(ui, &mut op.feed, u));
                changed |= row(ui, "Plunge feed", |ui| feed_edit(ui, &mut op.plunge_feed, u));
            });
            if ui.button("Compute from stock material & tool").on_hover_text("RPM = surface speed ÷ (π × diameter); feed = flutes × chip load × RPM").clicked() {
                feeds = true;
            }
        });
        egui::CollapsingHeader::new("Cut Parameters").default_open(true).show(ui, |ui| {
            use OpKind::*;
            let op = &mut self.job.ops[i];
            let deg = |ui: &mut Ui, v: &mut f64, lo: f64, hi: f64| ui.add(egui::DragValue::new(v).speed(0.5).range(lo..=hi).suffix("°")).changed();
            egui::Grid::new("cutp").num_columns(2).show(ui, |ui| {
                changed |= row(ui, "Top Z", |ui| len_edit(ui, &mut op.top_z, u));
                if kind.can_use_model() {
                    changed |= row(ui, "Use model", |ui| ui.checkbox(&mut op.use_model, "").on_hover_text("Cut down to the part model's surfaces under the tool instead of to a set depth").changed());
                }
                if !matches!(kind, Drill | Tap | ThreadMill) {
                    changed |= row(ui, "Span holes", |ui| ui.checkbox(&mut op.span_holes, "").on_hover_text("Carry the path across holes in the model's surfaces (with Use model) and in boundary faces, instead of going down into them or lifting over them").changed());
                }
                if kind.uses_part() {
                    changed |= row(ui, "Lowest Z", |ui| len_edit(ui, &mut op.depth, u));
                } else if !(kind.can_use_model() && op.use_model) {
                    match kind {
                        Chamfer => {}
                        VCarve => changed |= row(ui, "Max depth", |ui| len_edit(ui, &mut op.depth, u)),
                        TSlot => changed |= row(ui, "Slot depth below top", |ui| len_edit(ui, &mut op.depth, u)),
                        ThreadMill | Tap => changed |= row(ui, "Thread length", |ui| len_edit(ui, &mut op.depth, u)),
                        _ => changed |= row(ui, "Total depth", |ui| len_edit(ui, &mut op.depth, u)),
                    }
                }
                let step_label = match kind {
                    HoleProfile => Some("Helix pitch (per turn)"),
                    HFinish => Some("Z step"),
                    Facing | Pocket | SpiralPocket | Profile | ReMachine2D | Engrave | Slot | Saw | HolePocket | HRough | HReRough | Chamfer => Some("Step down"),
                    _ => None,
                };
                if let Some(l) = step_label {
                    changed |= row(ui, l, |ui| len_edit(ui, &mut op.step_down, u));
                }
                let uses_stepover = !matches!(kind, Profile | Engrave | Chamfer | Slot | Saw | Drill | Tap | HoleProfile | ThreadMill | CurveMachining | Pencil | Radial | HFinish);
                if uses_stepover {
                    changed |= row(ui, "Stepover", |ui| ui.add(egui::DragValue::new(&mut op.stepover_pct).speed(0.5).range(1.0..=95.0).suffix(" % of tool")).changed());
                }
                if matches!(kind, Profile | Pocket | SpiralPocket | ReMachine2D | TSlot | HoleProfile | HolePocket) || kind.uses_part() {
                    changed |= row(ui, "Leave stock", |ui| len_edit(ui, &mut op.leave_stock, u));
                }
                if matches!(kind, HRough | HReRough | PlungeRough | PlungeReRough | ParallelFinish | Valley | ClearFlats | ProjPocket) {
                    changed |= row(ui, "Pass angle", |ui| deg(ui, &mut op.angle, -180.0, 180.0));
                }
                if matches!(kind, HRough | HReRough) {
                    changed |= row(ui, "Cut pattern", |ui| {
                        let mut c = false;
                        ui.horizontal(|ui| {
                            c |= ui.radio_value(&mut op.offset_pattern, false, "Zig-zag").changed();
                            c |= ui.radio_value(&mut op.offset_pattern, true, "Offset").changed();
                        });
                        c
                    });
                }
                if kind == ParallelFinish {
                    changed |= row(ui, "Only areas flatter than", |ui| deg(ui, &mut op.slope_max, 0.0, 90.0));
                }
                if kind == HFinish {
                    changed |= row(ui, "Only areas steeper than", |ui| deg(ui, &mut op.slope_min, 0.0, 90.0));
                }
                if kind == Radial {
                    changed |= row(ui, "Angle between passes", |ui| deg(ui, &mut op.angle_step, 0.2, 45.0));
                }
                if kind == Offset3DProfile {
                    changed |= row(ui, "Number of passes", |ui| ui.add(egui::DragValue::new(&mut op.passes).range(1..=100)).changed());
                }
                if kind == Chamfer {
                    changed |= row(ui, "Chamfer width", |ui| len_edit(ui, &mut op.width, u));
                }
                if kind == TSlot {
                    changed |= row(ui, "Cut into wall by", |ui| len_edit(ui, &mut op.width, u));
                }
                if matches!(kind, Tap | ThreadMill) {
                    let mut c2 = false;
                    changed |= row(ui, "Thread pitch", |ui| {
                        c2 = len_edit(ui, &mut op.pitch, u);
                        c2
                    });
                    if c2 && kind == Tap {
                        feeds = true;
                    }
                }
                if kind == HoleProfile {
                    changed |= row(ui, "Side", |ui| {
                        let mut c = false;
                        ui.horizontal(|ui| {
                            c |= ui.radio_value(&mut op.hole_side, Side::Outside, "Outside").changed();
                            c |= ui.radio_value(&mut op.hole_side, Side::Inside, "Inside").changed();
                        });
                        c
                    });
                }
                if matches!(kind, Profile | Chamfer | TSlot | Offset3DProfile) {
                    changed |= row(ui, "Side", |ui| {
                        let mut c = false;
                        ui.horizontal(|ui| {
                            c |= ui.radio_value(&mut op.side, Side::Outside, "Outside").changed();
                            c |= ui.radio_value(&mut op.side, Side::Inside, "Inside").changed();
                            if kind == Profile {
                                c |= ui.radio_value(&mut op.side, Side::On, "On").changed();
                            }
                        });
                        c
                    });
                }
                if matches!(kind, Profile | Pocket | SpiralPocket | Chamfer | TSlot | HoleProfile | HolePocket | HFinish | Between2 | Offset3DPocket | Offset3DProfile | HRough | HReRough) {
                    changed |= row(ui, "Direction", |ui| {
                        let mut c = false;
                        ui.horizontal(|ui| {
                            c |= ui.radio_value(&mut op.climb, true, "Climb").changed();
                            c |= ui.radio_value(&mut op.climb, false, "Conventional").changed();
                        });
                        c
                    });
                }
                if kind.uses_sort() {
                    changed |= row(ui, "Feature order", |ui| {
                        let mut c = false;
                        egui::ComboBox::from_id_salt("featsort").width(230.0).selected_text(op.sort.label()).show_ui(ui, |ui| {
                            for o in FeatureSort::ALL {
                                c |= ui.selectable_value(&mut op.sort, o, o.label()).changed();
                            }
                        });
                        c
                    });
                }
                if kind == Pocket {
                    changed |= row(ui, "Spiral", |ui| ui.checkbox(&mut op.spiral, "").on_hover_text("Clear each level along a spiral: out from the centre, back in on the next level").changed());
                }
                if matches!(kind, Pocket | Profile) {
                    changed |= row(ui, "Entry at every level", |ui| ui.checkbox(&mut op.entry_each_level, "").on_hover_text("Off: the entry method only into the first level, straight down after that").changed());
                }
                if kind.can_multi_pass() {
                    changed |= row(ui, "Cut in depth levels", |ui| ui.checkbox(&mut op.multi_pass, "").on_hover_text("Work down to the surface in levels instead of in one pass").changed());
                    if op.multi_pass {
                        changed |= row(ui, "Step down", |ui| len_edit(ui, &mut op.step_down, u));
                    }
                }
                if kind.uses_order() {
                    changed |= row(ui, "Cut order", |ui| {
                        let mut c = false;
                        egui::ComboBox::from_id_salt("cutorder").width(230.0).selected_text(op.order.label()).show_ui(ui, |ui| {
                            for o in CutOrder::ALL {
                                c |= ui.selectable_value(&mut op.order, o, o.label()).changed();
                            }
                        });
                        c
                    });
                }
                if kind.uses_entry() {
                    changed |= row(ui, "Entry", |ui| {
                        let mut c = false;
                        egui::ComboBox::from_id_salt("entrykind").width(170.0).selected_text(op.entry.label()).show_ui(ui, |ui| {
                            for e in EntryKind::ALL {
                                c |= ui.selectable_value(&mut op.entry, e, e.label()).changed();
                            }
                        });
                        c
                    });
                    if op.entry != EntryKind::Plunge {
                        changed |= row(ui, "Ramp angle", |ui| deg(ui, &mut op.ramp_angle, 0.5, 45.0));
                    }
                }
                if kind == Profile {
                    if op.side != Side::On {
                        changed |= row(ui, "Lead in / out", |ui| {
                            let mut c = false;
                            ui.horizontal(|ui| {
                                for l in LeadKind::ALL {
                                    c |= ui.radio_value(&mut op.lead, l, l.label()).changed();
                                }
                            });
                            c
                        });
                        if op.lead == LeadKind::Arc {
                            changed |= row(ui, "Lead radius", |ui| len_edit(ui, &mut op.lead_radius, u));
                        }
                    }
                }
                if kind == Profile {
                    // Holding tabs: bridges left at the bottom of the cut.
                    changed |= row(ui, "Tabs", |ui| {
                        let mut c = false;
                        egui::ComboBox::from_id_salt("tabshape").selected_text(op.tab_shape.label()).show_ui(ui, |ui| {
                            for s in TabShape::ALL {
                                c |= ui.selectable_value(&mut op.tab_shape, s, s.label()).changed();
                            }
                        });
                        c
                    });
                    if op.tab_shape != TabShape::None {
                        changed |= row(ui, "Tab placement", |ui| {
                            let mut c = false;
                            ui.horizontal(|ui| {
                                for p in TabPlacement::ALL {
                                    c |= ui.radio_value(&mut op.tab_placement, p, p.label()).changed();
                                }
                            });
                            c
                        });
                        match op.tab_placement {
                            TabPlacement::Spacing => changed |= row(ui, "Tab spacing", |ui| len_edit(ui, &mut op.tab_spacing, u)),
                            TabPlacement::Count => changed |= row(ui, "Tabs per profile", |ui| ui.add(egui::DragValue::new(&mut op.tab_count).range(1..=200)).changed()),
                        }
                        changed |= row(ui, "Tab width", |ui| len_edit(ui, &mut op.tab_width, u));
                        changed |= row(ui, "Tab height", |ui| len_edit(ui, &mut op.tab_height, u));
                        changed |= row(ui, "Only on straight edges", |ui| ui.checkbox(&mut op.tab_straight_only, "").changed());
                        if op.tab_straight_only {
                            changed |= row(ui, "Straight edges longer than", |ui| len_edit(ui, &mut op.tab_min_straight, u));
                            changed |= row(ui, "Min tabs per edge", |ui| ui.add(egui::DragValue::new(&mut op.tab_edge_min).range(0..=50)).changed());
                            changed |= row(ui, "Max tabs per edge", |ui| ui.add(egui::DragValue::new(&mut op.tab_edge_max).range(1..=50)).changed());
                        }
                    }
                }
                if kind == Drill {
                    changed |= row(ui, "Cycle", |ui| {
                        let mut c = false;
                        egui::ComboBox::from_id_salt("cycle").selected_text(op.cycle.label()).show_ui(ui, |ui| {
                            for cy in DrillCycle::ALL {
                                c |= ui.selectable_value(&mut op.cycle, cy, cy.label()).changed();
                            }
                        });
                        c
                    });
                    if matches!(op.cycle, DrillCycle::Deep | DrillCycle::BreakChip) {
                        changed |= row(ui, "Peck step", |ui| len_edit(ui, &mut op.peck, u));
                    }
                    if op.cycle == DrillCycle::Countersink {
                        changed |= row(ui, "Dwell", |ui| ui.add(egui::DragValue::new(&mut op.dwell).speed(0.05).range(0.0..=60.0).suffix(" s")).changed());
                    }
                }
            });
        });
        if kind.uses_regions() {
            egui::CollapsingHeader::new(match kind {
                OpKind::Drill | OpKind::Tap | OpKind::HoleProfile | OpKind::HolePocket | OpKind::ThreadMill => "Holes (circle regions)",
                OpKind::Between2 => "Two curves (regions)",
                OpKind::CurveMachining | OpKind::Slot | OpKind::Saw | OpKind::Chamfer | OpKind::Engrave => "Curves (regions)",
                _ => "Regions",
            }).default_open(true).show(ui, |ui| {
                let op = &mut self.job.ops[i];
                ui.label(RichText::new("Tip: click curves in the 3D view to add or remove them.").weak().italics());
                ui.horizontal(|ui| {
                    if ui.small_button("Select all").clicked() {
                        op.regions = (0..self.job.regions.len()).collect();
                        changed = true;
                    }
                    if ui.small_button("Clear").clicked() {
                        op.regions.clear();
                        changed = true;
                    }
                });
                // Circles by diameter: one button per diameter found, plus a range.
                let mut dias: Vec<f64> = self
                    .job
                    .regions
                    .iter()
                    .filter_map(|s| if let ShapeKind::Circle { d } = s.kind { Some((d * 1000.0).round() / 1000.0) } else { None })
                    .collect();
                dias.sort_by(|a, b| a.partial_cmp(b).unwrap());
                dias.dedup();
                if !dias.is_empty() {
                    ui.label("Circles by diameter:");
                    ui.horizontal_wrapped(|ui| {
                        for d in &dias {
                            let n = circles_in_range(&self.job.regions, *d, *d).len();
                            let text = format!("Ø{}{} ({})", data::fmt_num(d / u.factor()), u.len_suffix(), n);
                            if ui.small_button(text).on_hover_text("Add every circle of this diameter").clicked() {
                                for k in circles_in_range(&self.job.regions, *d, *d) {
                                    if !op.regions.contains(&k) {
                                        op.regions.push(k);
                                    }
                                }
                                changed = true;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Ø from");
                        len_edit(ui, &mut self.dia_min, u);
                        ui.label("to");
                        len_edit(ui, &mut self.dia_max, u);
                    });
                    if self.dia_max < self.dia_min {
                        self.dia_max = self.dia_min;
                    }
                    let matches = circles_in_range(&self.job.regions, self.dia_min, self.dia_max);
                    ui.horizontal(|ui| {
                        if ui.button(format!("Add {} matching", matches.len())).clicked() {
                            for k in &matches {
                                if !op.regions.contains(k) {
                                    op.regions.push(*k);
                                }
                            }
                            changed = true;
                        }
                        if ui.button("Select only these").clicked() {
                            op.regions = matches.clone();
                            changed = true;
                        }
                        if ui.button("Remove these").clicked() {
                            op.regions.retain(|r| !matches.contains(r));
                            changed = true;
                        }
                    });
                    ui.separator();
                }
                for (k, s) in self.job.regions.iter().enumerate() {
                    let mut on = op.regions.contains(&k);
                    if ui.checkbox(&mut on, format!("{} ({})", s.name, s.kind.label())).changed() {
                        if on {
                            op.regions.push(k);
                        } else {
                            op.regions.retain(|&r| r != k);
                        }
                        changed = true;
                    }
                }
                if self.job.regions.is_empty() {
                    ui.label("Draw regions in the Regions tab first.");
                }
            });
        }
        egui::CollapsingHeader::new(format!("Limit cutting to regions ({})", self.job.ops[i].containment.len())).default_open(!self.job.ops[i].containment.is_empty()).show(ui, |ui| {
            ui.label(RichText::new("The tool only cuts inside the ticked closed regions (green). Shift+click a curve in the 3D view to add or remove it.").weak().italics());
            let op = &mut self.job.ops[i];
            let mut any = false;
            for (k, s) in self.job.regions.iter().enumerate() {
                if !s.closed() {
                    continue;
                }
                any = true;
                let mut on = op.containment.contains(&k);
                if ui.checkbox(&mut on, format!("{} ({})", s.name, s.kind.label())).changed() {
                    if on {
                        op.containment.push(k);
                    } else {
                        op.containment.retain(|&r| r != k);
                    }
                    changed = true;
                }
            }
            if !any {
                ui.label("Draw a closed region in the Regions tab first.");
            }
            if !op.containment.is_empty() && ui.small_button("No limit").clicked() {
                op.containment.clear();
                changed = true;
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button(RichText::new("Generate").strong()).clicked() {
                regen = true;
            }
            if let Some(tp) = self.paths.get(i).and_then(|p| p.as_ref()) {
                ui.label(format!("{} moves • {}", tp.moves.len(), fmt_time(tp.seconds)));
            }
        });
        if let Some(tp) = self.paths.get(i).and_then(|p| p.as_ref()) {
            for w in &tp.warnings {
                ui.colored_label(Color32::from_rgb(200, 120, 0), format!("! {}", w));
            }
        }
        if feeds {
            let job = self.job.clone();
            data::refresh_feeds(&mut self.job.ops[i], &job);
            changed = true;
        }
        if changed {
            if let Some(p) = self.paths.get_mut(i) {
                *p = None;
            }
            self.sim = None;
        }
        if regen {
            self.generate(i);
        }
    }

    fn tools_tab(&mut self, ui: &mut Ui) {
        let u = self.job.units;
        ui.label(RichText::new("Tools in this job").strong());
        for (k, t) in self.job.tools.iter().enumerate() {
            if ui.selectable_label(self.sel_tool == k, format!("T{}  {}  ({})", t.number, t.name, t.kind.label())).clicked() {
                self.sel_tool = k;
            }
        }
        ui.horizontal(|ui| {
            // The library follows the job's units: metric or imperial (fractional inch) tools.
            let lib = data::library(u);
            self.lib_pick = self.lib_pick.min(lib.len() - 1);
            egui::ComboBox::from_id_salt("lib").width(170.0).selected_text(data::tool_from_lib(&lib[self.lib_pick], 0, u).name).show_ui(ui, |ui| {
                for (k, l) in lib.iter().enumerate() {
                    ui.selectable_value(&mut self.lib_pick, k, data::tool_from_lib(l, 0, u).name);
                }
            });
            if ui.button(if u == Units::Inch { "+ Add from inch library" } else { "+ Add from metric library" }).clicked() {
                let n = self.job.tools.iter().map(|t| t.number).max().unwrap_or(0) + 1;
                self.job.tools.push(data::tool_from_lib(&lib[self.lib_pick], n, u));
                self.sel_tool = self.job.tools.len() - 1;
            }
        });
        ui.separator();
        let used = self.job.ops.iter().any(|o| o.tool == self.sel_tool);
        let mut changed = false;
        if let Some(t) = self.job.tools.get_mut(self.sel_tool) {
            egui::Grid::new("tooled").num_columns(2).show(ui, |ui| {
                changed |= row(ui, "Name", |ui| ui.text_edit_singleline(&mut t.name).changed());
                changed |= row(ui, "Tool number", |ui| ui.add(egui::DragValue::new(&mut t.number).range(1..=999)).changed());
                changed |= row(ui, "Type", |ui| {
                    let mut c = false;
                    egui::ComboBox::from_id_salt("tk").selected_text(t.kind.label()).show_ui(ui, |ui| {
                        for k in ToolKind::ALL {
                            c |= ui.selectable_value(&mut t.kind, k, k.label()).changed();
                        }
                    });
                    c
                });
                changed |= row(ui, "Diameter", |ui| len_edit(ui, &mut t.dia, u));
                if t.kind == ToolKind::VBit {
                    changed |= row(ui, "Included angle", |ui| ui.add(egui::DragValue::new(&mut t.angle).speed(0.5).range(5.0..=175.0).suffix("°")).changed());
                }
                if t.kind == ToolKind::CornerRadius {
                    changed |= row(ui, "Corner radius", |ui| len_edit(ui, &mut t.corner_r, u));
                }
                if t.kind == ToolKind::TSlot {
                    changed |= row(ui, "Cutter thickness", |ui| len_edit(ui, &mut t.flute_len, u));
                    if t.neck_dia <= 0.0 {
                        t.neck_dia = t.dia * 0.4;
                    }
                    changed |= row(ui, "Neck diameter", |ui| len_edit(ui, &mut t.neck_dia, u));
                } else {
                    changed |= row(ui, "Flute length", |ui| len_edit(ui, &mut t.flute_len, u));
                    if t.shank_dia <= 0.0 {
                        t.shank_dia = t.dia;
                    }
                    changed |= row(ui, "Shank diameter", |ui| len_edit(ui, &mut t.shank_dia, u));
                }
                changed |= row(ui, "Length below holder", |ui| len_edit(ui, &mut t.length, u));
                changed |= row(ui, "Flutes", |ui| ui.add(egui::DragValue::new(&mut t.flutes).range(1..=12)).changed());
                changed |= row(ui, "Material", |ui| {
                    let mut c = false;
                    ui.horizontal(|ui| {
                        c |= ui.radio_value(&mut t.material, ToolMaterial::Carbide, "Carbide").changed();
                        c |= ui.radio_value(&mut t.material, ToolMaterial::Hss, "HSS").changed();
                    });
                    c
                });
            });
            t.dia = t.dia.max(0.01);
            ui.add_space(4.0);
            let _ = ui.ctx().data_mut(|m| m.remove_temp::<crate::icons::Diagram>(egui::Id::unique(DIAG_KEY)));
            let vals = crate::icons::Values { op: None, tool: Some(t), units: u, clearance: 0.0 };
            crate::icons::diagram(ui, crate::icons::Diagram::Tool, &vals, 170.0);
        }
        if changed {
            for (k, op) in self.job.ops.iter().enumerate() {
                if op.tool == self.sel_tool {
                    if let Some(p) = self.paths.get_mut(k) {
                        *p = None;
                    }
                }
            }
            self.sim = None;
        }
        if !used && self.job.tools.len() > 1 && ui.button("Remove tool").clicked() {
            let k = self.sel_tool;
            self.job.tools.remove(k);
            for op in self.job.ops.iter_mut() {
                if op.tool > k {
                    op.tool -= 1;
                }
            }
            self.sel_tool = 0;
        }
    }

    fn setup_tab(&mut self, ui: &mut Ui) {
        let mut changed = false;
        let mut stock_changed = false;
        ui.label(RichText::new("Job").strong());
        egui::Grid::new("setup").num_columns(2).show(ui, |ui| {
            ui.label("Units");
            ui.horizontal(|ui| {
                // Switching exchanges the standard tools for the other library's nearest sizes.
                let mut units = self.job.units;
                ui.radio_value(&mut units, Units::Mm, "Metric (mm)");
                ui.radio_value(&mut units, Units::Inch, "Imperial (inch)");
                if units != self.job.units {
                    data::set_units(&mut self.job, units);
                    self.lib_pick = 0;
                    changed = true;
                }
            });
            ui.end_row();
            let u = self.job.units;
            ui.label("Post-processor");
            egui::ComboBox::from_id_salt("post").selected_text(self.job.post.label()).show_ui(ui, |ui| {
                for p in PostKind::ALL {
                    ui.selectable_value(&mut self.job.post, p, p.label());
                }
            });
            ui.end_row();
            changed |= row(ui, "Clearance above stock", |ui| len_edit(ui, &mut self.job.clearance, u));
            // Where the program's X0 Y0 Z0 is in the model.
            for (k, axis) in ["X", "Y", "Z"].iter().enumerate() {
                // The first setup's work zero (a job from before setups: the job's own origin).
                let zero = match self.job.setups.first_mut() {
                    Some(su) => &mut su.origin[k],
                    None => &mut self.job.origin[k],
                };
                changed |= row(ui, &format!("Work zero {axis}"), |ui| len_edit(ui, zero, u));
            }
            changed |= row(ui, "Travel low over machined areas", |ui| {
                ui.checkbox(&mut self.job.stock_aware, "")
                    .on_hover_text("Between cuts, clear what earlier operations left of the stock (and the part) instead of the full stock height. Applies when all operations are generated together.")
                    .changed()
            });
            changed |= row(ui, "Max spindle speed", |ui| ui.add(egui::DragValue::new(&mut self.job.max_spindle).speed(100.0).range(0.0..=100000.0).suffix(" RPM")).changed());
            ui.label("Stock material");
            egui::ComboBox::from_id_salt("mat").width(200.0).selected_text(MATERIALS[self.job.material].name).show_ui(ui, |ui| {
                for (k, m) in MATERIALS.iter().enumerate() {
                    ui.selectable_value(&mut self.job.material, k, m.name);
                }
            });
            ui.end_row();
        });
        ui.separator();
        {
            let _ = ui.ctx().data_mut(|m| m.remove_temp::<crate::icons::Diagram>(egui::Id::unique(DIAG_KEY)));
            let vals = crate::icons::Values { op: None, tool: None, units: self.job.units, clearance: self.job.clearance };
            crate::icons::diagram(ui, crate::icons::Diagram::Clearance, &vals, 120.0);
        }
        ui.label(RichText::new("Box stock").strong());
        let u = self.job.units;
        egui::Grid::new("stock").num_columns(4).show(ui, |ui| {
            ui.label("");
            ui.label("X");
            ui.label("Y");
            ui.label("Z");
            ui.end_row();
            ui.label("Corner");
            for k in 0..3 {
                stock_changed |= len_edit(ui, &mut self.job.stock.min[k], u);
            }
            ui.end_row();
            ui.label("Size");
            for k in 0..3 {
                stock_changed |= len_edit(ui, &mut self.job.stock.size[k], u);
                self.job.stock.size[k] = self.job.stock.size[k].max(0.1);
            }
            ui.end_row();
        });
        if let Some(p) = &self.part {
            ui.label(format!(
                "Part: {} triangles, {:.1} × {:.1} × {:.1}{}",
                p.tris.len(),
                (p.max[0] - p.min[0]) as f64 / u.factor(),
                (p.max[1] - p.min[1]) as f64 / u.factor(),
                (p.max[2] - p.min[2]) as f64 / u.factor(),
                u.len_suffix()
            ));
            if ui.button("Fit stock to part").clicked() {
                let pad = 2.0;
                self.job.stock = Stock {
                    min: [p.min[0] as f64 - pad, p.min[1] as f64 - pad, p.min[2] as f64],
                    size: [(p.max[0] - p.min[0]) as f64 + 2.0 * pad, (p.max[1] - p.min[1]) as f64 + 2.0 * pad, (p.max[2] - p.min[2]) as f64 + 1.0],
                };
                stock_changed = true;
            }
        }
        if ui.button("Import part (STL)…").clicked() {
            self.import_stl();
        }
        if stock_changed {
            self.invalidate_all();
        } else if changed {
            for p in self.paths.iter_mut() {
                *p = None;
            }
            self.sim = None;
        }
    }

    fn regions_tab(&mut self, ui: &mut Ui) {
        let u = self.job.units;
        ui.label(RichText::new("2D regions (for profiling, pocketing, engraving and holes)").strong());
        ui.horizontal_wrapped(|ui| {
            let mut add = None;
            if ui.button("+ Rectangle").clicked() {
                add = Some(ShapeKind::Rect { w: 40.0, h: 25.0, r: 3.0 });
            }
            if ui.button("+ Circle").clicked() {
                add = Some(ShapeKind::Circle { d: 20.0 });
            }
            if ui.button("+ Polygon").clicked() {
                add = Some(ShapeKind::Polygon { sides: 6, d: 30.0 });
            }
            if ui.button("+ Slot").clicked() {
                add = Some(ShapeKind::Slot { len: 40.0, w: 10.0 });
            }
            if let Some(kind) = add {
                let s = &self.job.stock;
                self.job.regions.push(Shape {
                    name: format!("{} {}", kind.label(), self.job.regions.len() + 1),
                    kind,
                    cx: s.min[0] + s.size[0] * 0.5,
                    cy: s.min[1] + s.size[1] * 0.5,
                    angle: 0.0,
                    pts: vec![],
                });
                self.sel_region = Some(self.job.regions.len() - 1);
            }
        });
        ui.separator();
        for (k, s) in self.job.regions.iter().enumerate() {
            if ui.selectable_label(self.sel_region == Some(k), format!("{} — {}", s.name, s.kind.label())).clicked() {
                self.sel_region = Some(k);
            }
        }
        ui.separator();
        let mut changed = false;
        let remove;
        if let Some(k) = self.sel_region.filter(|&k| k < self.job.regions.len()) {
            let s = &mut self.job.regions[k];
            egui::Grid::new("regioned").num_columns(2).show(ui, |ui| {
                changed |= row(ui, "Name", |ui| ui.text_edit_singleline(&mut s.name).changed());
                changed |= row(ui, "Centre X", |ui| len_edit(ui, &mut s.cx, u));
                changed |= row(ui, "Centre Y", |ui| len_edit(ui, &mut s.cy, u));
                changed |= row(ui, "Rotation", |ui| ui.add(egui::DragValue::new(&mut s.angle).speed(1.0).suffix("°")).changed());
                match &mut s.kind {
                    ShapeKind::Rect { w, h, r } => {
                        changed |= row(ui, "Width", |ui| len_edit(ui, w, u));
                        changed |= row(ui, "Height", |ui| len_edit(ui, h, u));
                        changed |= row(ui, "Corner radius", |ui| len_edit(ui, r, u));
                    }
                    ShapeKind::Circle { d } => {
                        changed |= row(ui, "Diameter", |ui| len_edit(ui, d, u));
                    }
                    ShapeKind::Polygon { sides, d } => {
                        changed |= row(ui, "Sides", |ui| ui.add(egui::DragValue::new(sides).range(3..=64)).changed());
                        changed |= row(ui, "Across corners", |ui| len_edit(ui, d, u));
                    }
                    ShapeKind::Slot { len, w } => {
                        changed |= row(ui, "Length", |ui| len_edit(ui, len, u));
                        changed |= row(ui, "Width", |ui| len_edit(ui, w, u));
                    }
                    ShapeKind::Polyline { closed } => {
                        ui.label("Points");
                        ui.label(format!("{} ({})", s.pts.len(), if *closed { "closed" } else { "open" }));
                        ui.end_row();
                    }
                }
            });
            remove = ui.button("Delete region").clicked();
            if changed || remove {
                for (oi, op) in self.job.ops.iter().enumerate() {
                    if op.regions.contains(&k) {
                        if let Some(p) = self.paths.get_mut(oi) {
                            *p = None;
                        }
                    }
                }
                self.sim = None;
            }
            if remove {
                self.job.regions.remove(k);
                for op in self.job.ops.iter_mut() {
                    for list in [&mut op.regions, &mut op.containment] {
                        list.retain(|&r| r != k);
                        for r in list.iter_mut() {
                            if *r > k {
                                *r -= 1;
                            }
                        }
                    }
                }
                self.sel_region = None;
            }
        }
    }

    fn viewport(&mut self, ui: &mut Ui) {
        let rect = ui.available_rect_before_wrap();
        let (resp, painter) = ui.allocate_painter(rect.size(), Sense::click_and_drag());
        let rect = resp.rect;
        // Background gradient.
        {
            let mut m = egui::epaint::Mesh::default();
            let top = Color32::from_rgb(62, 70, 84);
            let bot = Color32::from_rgb(28, 31, 38);
            let base = 0u32;
            for (p, c) in [(rect.left_top(), top), (rect.right_top(), top), (rect.right_bottom(), bot), (rect.left_bottom(), bot)] {
                m.vertices.push(egui::epaint::Vertex { pos: p, uv: egui::epaint::WHITE_UV, color: c });
            }
            m.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            painter.add(egui::Shape::mesh(m));
        }
        if !self.fitted {
            let s = &self.job.stock;
            self.cam.fit(s.min, s.max(), rect);
            self.fitted = true;
        }
        // Mouse: left drag orbit, right/middle drag pan, wheel zoom.
        if resp.dragged_by(egui::PointerButton::Primary) {
            let d = resp.drag_delta();
            self.cam.yaw += d.x as f64 * 0.008;
            self.cam.pitch = (self.cam.pitch + d.y as f64 * 0.008).clamp(-0.2, std::f64::consts::FRAC_PI_2);
        }
        if resp.dragged_by(egui::PointerButton::Secondary) || resp.dragged_by(egui::PointerButton::Middle) {
            let d = resp.drag_delta();
            let (cy, sy) = (self.cam.yaw.cos(), self.cam.yaw.sin());
            let (sp, cp) = (self.cam.pitch.sin(), self.cam.pitch.cos());
            let dx = -d.x as f64 / self.cam.zoom;
            let dup = d.y as f64 / self.cam.zoom;
            // Screen right = (cos yaw, -sin yaw, 0); screen up = (sin yaw * sp, cos yaw * sp, cp)
            self.cam.target[0] += dx * cy + dup * sy * sp;
            self.cam.target[1] += -dx * sy + dup * cy * sp;
            self.cam.target[2] += dup * cp;
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.cam.zoom *= (scroll as f64 * 0.0025).exp();
            }
        }
        let pr = Projector::new(&self.cam, rect);
        let mut lines = LineBatch::default();
        view::table_grid(&mut lines, &pr, &self.job);
        view::axes(&mut lines, &pr, 15.0);
        painter.add(lines.into_shape());

        let sim_shown = self.show_sim && self.sim.is_some();
        if sim_shown {
            let detail = match self.sim_quality {
                Quality::Standard => 220.0,
                Quality::Medium => 330.0,
                Quality::Fine => 440.0,
                Quality::SuperFine => 600.0,
            };
            let player = &mut self.sim.as_mut().unwrap().player;
            match player.dexel.as_mut().filter(|_| !self.stock_gl.failed()) {
                Some(d) => {
                    self.stock_gl.update(d.id, d.take_meshes());
                    let far = |a: usize| (d.min[a] - self.cam.target[a]).abs().max((d.max[a] - self.cam.target[a]).abs());
                    let reach = (far(0).powi(2) + far(1).powi(2) + far(2).powi(2)).sqrt() * 1.05;
                    painter.add(self.stock_gl.paint(rect, &self.cam, reach));
                }
                None => {
                    for s in view::zmap_shapes(&pr, &player.zmap, detail) {
                        painter.add(s);
                    }
                }
            }
        } else if self.show_part {
            if let Some(p) = &self.part {
                for s in view::part_shapes(&pr, p) {
                    painter.add(s);
                }
            }
        }
        let mut lines = LineBatch::default();
        if self.show_stock && !sim_shown {
            view::box_lines(&mut lines, &pr, self.job.stock.min, self.job.stock.max(), view::STOCK_COLOR);
        }
        // Picking curves / regions with the mouse.
        let hover_pos = resp.hover_pos();
        self.hover_region = hover_pos.and_then(|p| pick_region(&pr, &self.job, p));
        let shift = ui.input(|i| i.modifiers.shift);
        if resp.clicked() && shift {
            if let (Some(k), Some(i)) = (self.hover_region, self.selected.filter(|&i| i < self.job.ops.len())) {
                let op = &mut self.job.ops[i];
                let name = self.job.regions[k].name.clone();
                if !self.job.regions[k].closed() {
                    self.status = format!("{} is an open curve; only closed curves can limit an operation", name);
                } else if let Some(pos) = op.containment.iter().position(|&r| r == k) {
                    op.containment.remove(pos);
                    self.status = format!("{} no longer limits {}", name, op.name);
                } else {
                    op.containment.push(k);
                    self.status = format!("{} now limits {}", name, op.name);
                }
                if let Some(p) = self.paths.get_mut(i) {
                    *p = None;
                }
                self.sim = None;
            }
        } else if resp.clicked() {
            let op_i = self.selected.filter(|&i| self.tab == Tab::Program && self.job.ops.get(i).map(|o| o.kind.uses_regions()).unwrap_or(false));
            match (self.hover_region, op_i) {
                (Some(k), Some(i)) => {
                    let op = &mut self.job.ops[i];
                    let name = &self.job.regions[k].name;
                    if let Some(pos) = op.regions.iter().position(|&r| r == k) {
                        op.regions.remove(pos);
                        self.status = format!("Removed {} from {}", name, op.name);
                    } else {
                        op.regions.push(k);
                        self.status = format!("Added {} to {}", name, op.name);
                    }
                    if let Some(p) = self.paths.get_mut(i) {
                        *p = None;
                    }
                    self.sim = None;
                }
                (Some(k), None) => {
                    self.sel_region = Some(k);
                    self.tab = Tab::Regions;
                    self.status = format!("Selected {}", self.job.regions[k].name);
                }
                (None, _) => {}
            }
        }
        // Regions of the selected operation (or all, faint).
        let sel_regions: Vec<usize> = self.selected.and_then(|i| self.job.ops.get(i)).map(|o| o.regions.clone()).unwrap_or_default();
        let limit_regions: Vec<usize> = self.selected.and_then(|i| self.job.ops.get(i)).map(|o| o.containment.clone()).unwrap_or_default();
        for (k, s) in self.job.regions.iter().enumerate() {
            let pts = geom::shape_outline(s);
            let z = self.job.stock.top();
            let hi = sel_regions.contains(&k) || (self.tab == Tab::Regions && self.sel_region == Some(k));
            let hover = self.hover_region == Some(k);
            let c = if hover {
                Color32::from_rgb(255, 255, 255)
            } else if limit_regions.contains(&k) {
                Color32::from_rgb(70, 220, 110)
            } else if hi {
                Color32::from_rgb(255, 155, 0)
            } else {
                Color32::from_rgba_unmultiplied(255, 200, 120, 90)
            };
            let w = if hover { 3.0 } else if hi || limit_regions.contains(&k) { 2.0 } else { 1.0 };
            for j in 0..pts.len() {
                let a = pr.project([pts[j][0], pts[j][1], z]).0;
                let b = pr.project([pts[(j + 1) % pts.len()][0], pts[(j + 1) % pts.len()][1], z]).0;
                lines.seg(a, b, w, c);
            }
        }
        if let (Some(k), Some(p)) = (self.hover_region, hover_pos) {
            let s = &self.job.regions[k];
            let size = match s.kind {
                ShapeKind::Circle { d } => format!(" Ø{}{}", data::fmt_num(d / self.job.units.factor()), self.job.units.len_suffix()),
                _ => String::new(),
            };
            let picked = if sel_regions.contains(&k) { " ✔" } else { "" };
            painter.text(p + egui::vec2(14.0, -14.0), egui::Align2::LEFT_BOTTOM, format!("{}{}{}", s.name, size, picked), egui::FontId::proportional(13.0), Color32::WHITE);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // Toolpaths.
        let playing_op = self.sim.as_ref().filter(|s| !s.player.done).and_then(|s| s.order.get(s.player.op_i).map(|&o| (o, s.player.mv_i)));
        let tool_pos = self.sim.as_ref().filter(|s| !s.player.done).and_then(|s| s.player.pos);
        match self.path_show {
            PathShow::None => {}
            PathShow::All => {
                for (k, p) in self.paths.iter().enumerate() {
                    if let Some(tp) = p {
                        if self.job.ops[k].enabled {
                            view::toolpath_lines(&mut lines, &pr, tp, None, Some(k) != self.selected);
                        }
                    }
                }
            }
            PathShow::Selected => {
                let k = playing_op.map(|p| p.0).or(self.selected);
                if let Some(tp) = k.and_then(|k| self.paths.get(k)).and_then(|p| p.as_ref()) {
                    let upto = playing_op.map(|p| p.1.max(1));
                    view::toolpath_lines(&mut lines, &pr, tp, upto, false);
                }
            }
        }
        painter.add(lines.into_shape());
        // The tool at the simulation position.
        if let (Some((oi, _)), Some(pos)) = (playing_op, tool_pos) {
            if let Some(tool) = self.job.tools.get(self.job.ops[oi].tool) {
                for s in view::tool_shape(&pr, tool, pos) {
                    painter.add(s);
                }
            }
        }
        // View buttons and legend.
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)).layout(egui::Layout::top_down(egui::Align::Max)));
        child.horizontal(|ui| {
            if ui.button("Fit").clicked() {
                let s = &self.job.stock;
                self.cam.fit(s.min, s.max(), rect);
            }
            if ui.button("Front").clicked() {
                self.cam.yaw = 0.0;
                self.cam.pitch = 0.0;
            }
            if ui.button("Top").clicked() {
                self.cam.yaw = 0.0;
                self.cam.pitch = std::f64::consts::FRAC_PI_2;
            }
            if ui.button("Iso").clicked() {
                let z = self.cam.zoom;
                let t = self.cam.target;
                self.cam = Camera::iso();
                self.cam.zoom = z;
                self.cam.target = t;
            }
        });
        let legend = [
            ("Cut", view::move_color(MoveKind::Cut)),
            ("Span (over a hole)", view::move_color(MoveKind::Span)),
            ("Plunge", view::move_color(MoveKind::Plunge)),
            ("Retract", view::move_color(MoveKind::Retract)),
            ("Rapid", view::move_color(MoveKind::Rapid)),
        ];
        let mut y = rect.bottom() - 14.0;
        for (name, c) in legend.iter().rev() {
            painter.line_segment([egui::pos2(rect.left() + 12.0, y), egui::pos2(rect.left() + 30.0, y)], egui::Stroke::new(3.0, *c));
            painter.text(egui::pos2(rect.left() + 36.0, y), egui::Align2::LEFT_CENTER, *name, egui::FontId::proportional(12.0), Color32::from_gray(220));
            y -= 17.0;
        }
        let title = match self.selected.and_then(|i| self.job.ops.get(i)) {
            Some(op) => format!("{} — {}", op.name, self.job.tools.get(op.tool).map(|t| t.name.as_str()).unwrap_or("")),
            None => String::new(),
        };
        painter.text(rect.left_top() + egui::vec2(12.0, 12.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(14.0), Color32::from_gray(230));
        let _ = MoveKind::Rapid;
    }
}

/// Indices of circle regions whose diameter lies in [lo, hi].
fn circles_in_range(regions: &[Shape], lo: f64, hi: f64) -> Vec<usize> {
    regions
        .iter()
        .enumerate()
        .filter_map(|(k, s)| match s.kind {
            ShapeKind::Circle { d } if d >= lo - 1e-3 && d <= hi + 1e-3 => Some(k),
            _ => None,
        })
        .collect()
}

/// The region under the mouse: the nearest outline within a few pixels, otherwise the smallest
/// region whose inside holds the pointer.
fn pick_region(pr: &Projector, job: &Job, p: egui::Pos2) -> Option<usize> {
    let z = job.stock.top();
    let mut best_edge: Option<(f32, usize)> = None;
    let mut best_inside: Option<(f32, usize)> = None;
    for (k, s) in job.regions.iter().enumerate() {
        let pts: Vec<egui::Pos2> = geom::shape_outline(s).iter().map(|q| pr.project([q[0], q[1], z]).0).collect();
        let n = pts.len();
        let mut dmin = f32::MAX;
        let mut inside = false;
        let mut area = 0.0f32;
        for w in 0..n {
            let (a, b) = (pts[w], pts[(w + 1) % n]);
            let ab = b - a;
            let t = (((p - a).dot(ab)) / ab.length_sq().max(1e-6)).clamp(0.0, 1.0);
            dmin = dmin.min((a + ab * t - p).length());
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y) {
                inside = !inside;
            }
            area += a.x * b.y - b.x * a.y;
        }
        if dmin <= 8.0 && best_edge.map(|(d, _)| dmin < d).unwrap_or(true) {
            best_edge = Some((dmin, k));
        }
        let area = area.abs() * 0.5;
        if inside && best_inside.map(|(a, _)| area < a).unwrap_or(true) {
            best_inside = Some((area, k));
        }
    }
    best_edge.or(best_inside).map(|(_, k)| k)
}

/// Where the Rhino plug-in is packaged: RhinoPlugin next to the app (found from the program's
/// location, falling back to the folder it was built in).
fn rhino_plugin_folder() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for dir in exe.ancestors().skip(1).take(4) {
            let p = dir.join("RhinoPlugin");
            if p.is_dir() {
                return p;
            }
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("RhinoPlugin")
}
