//! Interface gráfica (egui). Nada aqui roda na thread de áudio.

use crate::chain::{build_slot, Preset, SlotKind, SlotSpec, VstUi};
use crate::dsp::effects::BuiltinKind;
use crate::engine::{self, Cmd, DeviceConfig, DeviceList, Master, Running, Slot, Stats};
use crate::params::{gain_to_db, ParamKind, SlotShared};
use crate::tuner::Tuner;
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use vst3_host::realtime::RtControl;

struct UiSlot {
    spec: SlotSpec,
    shared: Arc<SlotShared>,
    vst: Option<VstUi>,
    warning: Option<String>,
    /// Está na cadeia que está tocando agora.
    loaded: bool,
    error: Option<String>,
}

impl UiSlot {
    fn idle(spec: SlotSpec) -> Self {
        let shared = Arc::new(SlotShared::new(spec.kind.defs(), &spec.valores, spec.desligado));
        Self { spec, shared, vst: None, warning: None, loaded: false, error: None }
    }
    fn sync_spec(&mut self) {
        self.spec.valores = self.shared.values();
        self.spec.desligado = self.shared.bypassed();
    }
}

pub struct App {
    cfg: DeviceConfig,
    hosts: Vec<String>,
    devices: Option<DeviceList>,
    preset: Preset,
    preset_path: Option<PathBuf>,
    slots: Vec<UiSlot>,
    master: Arc<Master>,
    stats: Arc<Stats>,
    running: Option<Running>,
    graveyard: Vec<RtControl>,
    status: String,
    error: Option<String>,
    meter_in: f32,
    meter_out: f32,
    cpu: f32,
    limiting: f32,
    tuner: Tuner,
    show_tuner: bool,
}

impl App {
    pub fn new(preset: Preset, preset_path: Option<PathBuf>) -> Self {
        let cfg = DeviceConfig::default();
        let master = Arc::new(Master::new(preset.ganho_entrada_db, preset.volume_saida_db));
        let slots = preset.blocos.iter().cloned().map(UiSlot::idle).collect();
        let mut app = Self {
            hosts: engine::host_names(),
            devices: None,
            cfg,
            preset,
            preset_path,
            slots,
            master,
            stats: Arc::new(Stats::default()),
            running: None,
            graveyard: Vec::new(),
            status: "Parado. Escolha a placa de som e clique em ▶ Ligar.".into(),
            error: None,
            meter_in: -90.0,
            meter_out: -90.0,
            cpu: 0.0,
            limiting: 0.0,
            tuner: Tuner::new(48000.0),
            show_tuner: false,
        };
        app.refresh_devices();
        app
    }

    fn refresh_devices(&mut self) {
        match engine::list_devices(&self.cfg.host) {
            Ok(d) => self.devices = Some(d),
            Err(e) => self.error = Some(format!("Não consegui listar dispositivos: {e:#}")),
        }
    }

    // ------------------------------------------------------------ áudio

    fn start(&mut self) {
        self.stop();
        self.error = None;
        let sr = match engine::resolve_sample_rate(&self.cfg) {
            Ok(sr) => sr,
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                return;
            }
        };
        let mut chain = Vec::new();
        let mut problems = Vec::new();
        for s in self.slots.iter_mut() {
            s.sync_spec();
            match build_slot(&s.spec, sr as f32) {
                Ok(b) => {
                    s.shared = b.shared.clone();
                    s.vst = b.vst;
                    s.warning = b.warning;
                    s.loaded = true;
                    s.error = None;
                    chain.push(Slot { proc: b.proc, shared: b.shared });
                }
                Err(e) => {
                    s.loaded = false;
                    s.error = Some(format!("{e:#}"));
                    problems.push(s.spec.kind.title());
                }
            }
        }
        self.stats = Arc::new(Stats::default());
        match engine::start(&self.cfg, sr, chain, self.master.clone(), self.stats.clone()) {
            Ok(r) => {
                self.tuner = Tuner::new(r.sample_rate as f32);
                self.status = format!(
                    "Tocando · {} Hz · buffer {} · entrada {} canal(is), saída {} canal(is)",
                    r.sample_rate,
                    r.buffer.map(|b| b.to_string()).unwrap_or_else(|| "padrão".into()),
                    r.in_channels,
                    r.out_channels
                );
                self.running = Some(r);
                if !problems.is_empty() {
                    self.error = Some(format!("Não carregou: {}", problems.join(", ")));
                }
            }
            Err(e) => {
                self.error = Some(format!("Falha ao abrir a placa: {e:#}"));
                self.release_plugins();
            }
        }
    }

    fn stop(&mut self) {
        if self.running.take().is_some() {
            self.status = "Parado.".into();
        }
        self.release_plugins();
    }

    /// Libera os plugins VST3 na thread que os criou (esta), depois das streams.
    fn release_plugins(&mut self) {
        for s in self.slots.iter_mut() {
            s.sync_spec();
            if let Some(mut v) = s.vst.take() {
                v.control.service_teardown();
            }
            s.loaded = false;
        }
        for mut c in self.graveyard.drain(..) {
            c.service_teardown();
        }
    }

    fn engine_index(&self, i: usize) -> usize {
        self.slots[..i].iter().filter(|s| s.loaded).count()
    }

    fn send(&mut self, cmd: Cmd) {
        if let Some(r) = self.running.as_mut() {
            if r.cmds.push(cmd).is_err() {
                self.error = Some("Fila de comandos cheia; tente de novo.".into());
            }
        }
    }

    fn add_slot(&mut self, spec: SlotSpec) {
        let mut ui = UiSlot::idle(spec);
        let idx = self.slots.len();
        if let Some(sr) = self.running.as_ref().map(|r| r.sample_rate) {
            match build_slot(&ui.spec, sr as f32) {
                Ok(b) => {
                    ui.shared = b.shared.clone();
                    ui.vst = b.vst;
                    ui.warning = b.warning;
                    ui.loaded = true;
                    let ei = self.engine_index(idx);
                    self.send(Cmd::Insert(ei, Slot { proc: b.proc, shared: b.shared }));
                }
                Err(e) => {
                    self.error = Some(format!("{e:#}"));
                    return;
                }
            }
        }
        self.slots.push(ui);
    }

    fn remove_slot(&mut self, i: usize) {
        if self.slots[i].loaded {
            let ei = self.engine_index(i);
            self.send(Cmd::Remove(ei));
        }
        let mut s = self.slots.remove(i);
        if let Some(v) = s.vst.take() {
            self.graveyard.push(v.control);
        }
    }

    fn swap_up(&mut self, i: usize) {
        if i == 0 {
            return;
        }
        if self.slots[i].loaded && self.slots[i - 1].loaded {
            let ei = self.engine_index(i);
            self.send(Cmd::Move(ei, ei - 1));
        }
        self.slots.swap(i, i - 1);
    }

    fn poll(&mut self) {
        let stats = self.stats.clone();
        let decay = |cur: f32, new_db: f32| if new_db > cur { new_db } else { (cur - 1.5).max(new_db) };
        self.meter_in = decay(self.meter_in, gain_to_db(stats.in_peak.get()));
        self.meter_out = decay(self.meter_out, gain_to_db(stats.out_peak.get()));
        stats.in_peak.set(0.0);
        stats.out_peak.set(0.0);
        self.cpu = self.cpu * 0.8 + stats.cpu.get() * 0.2;
        stats.cpu.set(0.0);
        self.limiting = -gain_to_db(stats.limit_gain.get().max(1e-6));
        stats.limit_gain.set(1.0);

        let mut freed = false;
        if let Some(r) = self.running.as_mut() {
            while let Ok(slot) = r.garbage.pop() {
                drop(slot);
                freed = true;
            }
            let mut buf = Vec::new();
            while let Ok(x) = r.tuner.pop() {
                buf.push(x);
            }
            if self.show_tuner {
                self.tuner.push(buf);
                self.tuner.analyze();
            }
        }
        if freed {
            self.graveyard.retain_mut(|c| !c.service_teardown());
        }
        if self.stats.stream_error.swap(false, Ordering::Relaxed) {
            self.error = Some("A placa de som reportou um erro (desconectada?). Clique em ▶ Ligar de novo.".into());
        }
        self.master.tuner.store(self.show_tuner && self.running.is_some(), Ordering::Relaxed);
    }

    fn current_preset(&mut self) -> Preset {
        for s in self.slots.iter_mut() {
            s.sync_spec();
        }
        Preset {
            nome: self.preset.nome.clone(),
            ganho_entrada_db: self.master.in_gain_db.get(),
            volume_saida_db: self.master.out_gain_db.get(),
            blocos: self.slots.iter().map(|s| s.spec.clone()).collect(),
        }
    }

    fn load_preset(&mut self, p: Preset, path: Option<PathBuf>) {
        let was_running = self.running.is_some();
        self.stop();
        self.master.in_gain_db.set(p.ganho_entrada_db);
        self.master.out_gain_db.set(p.volume_saida_db);
        self.slots = p.blocos.iter().cloned().map(UiSlot::idle).collect();
        self.preset = p;
        self.preset_path = path;
        if was_running {
            self.start();
        }
    }

    // ------------------------------------------------------------ desenho

    fn ui_top(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("🎸 Corrosion");
            ui.separator();
            if self.running.is_some() {
                if ui.button(RichText::new("■ Parar").size(16.0)).clicked() {
                    self.stop();
                }
            } else if ui.button(RichText::new("▶ Ligar").size(16.0).color(Color32::LIGHT_GREEN)).clicked() {
                self.start();
            }
            if self.running.is_some() && ui.button("⟲ Zerar caudas").on_hover_text("Corta delays/reverbs e reinicia os efeitos").clicked() {
                self.send(Cmd::ResetAll);
            }
            let mut mute = self.master.mute.load(Ordering::Relaxed);
            if ui.toggle_value(&mut mute, "🔇 Mudo").changed() {
                self.master.mute.store(mute, Ordering::Relaxed);
            }
            ui.separator();
            meter(ui, "Entrada", self.meter_in);
            meter(ui, "Saída", self.meter_out);
            ui.separator();
            if let Some(r) = &self.running {
                let cb = self.stats.callback_frames.load(Ordering::Relaxed);
                ui.label(format!("Latência ≈ {:.1} ms", r.latency_ms(self.cfg.safety, cb)))
                    .on_hover_text("Buffer de entrada + saída + margem. O conversor da placa soma ~1–2 ms.");
                let cpu_col = if self.cpu > 0.7 { Color32::LIGHT_RED } else { ui.visuals().text_color() };
                ui.label(RichText::new(format!("DSP {:.0}%", self.cpu * 100.0)).color(cpu_col))
                    .on_hover_text("Tempo de processamento ÷ tempo disponível por buffer. Acima de 100% = estalos.");
                let x = self.stats.xruns.load(Ordering::Relaxed);
                if x > 0 {
                    ui.label(RichText::new(format!("falhas: {x}")).color(Color32::YELLOW))
                        .on_hover_text("Vezes que faltou áudio da entrada. Aumente o buffer ou a margem.");
                }
                if self.limiting > 0.5 {
                    ui.label(RichText::new(format!("limitando −{:.0} dB", self.limiting)).color(Color32::YELLOW));
                }
            }
        });
        ui.label(RichText::new(&self.status).small());
        if let Some(e) = self.error.clone() {
            ui.horizontal(|ui| {
                ui.colored_label(Color32::LIGHT_RED, e);
                if ui.small_button("✕").clicked() {
                    self.error = None;
                }
            });
        }
    }

    fn ui_side(&mut self, ui: &mut egui::Ui) {
        ui.heading("Placa de som");
        let before = self.cfg.clone();
        egui::ComboBox::from_label("Driver")
            .selected_text(self.cfg.host.clone())
            .show_ui(ui, |ui| {
                for h in &self.hosts {
                    ui.selectable_value(&mut self.cfg.host, h.clone(), h);
                }
            });
        if self.cfg.host != before.host {
            self.refresh_devices();
        }
        if let Some(d) = &self.devices {
            egui::ComboBox::from_label("Entrada")
                .width(200.0)
                .selected_text(short(&self.cfg.input))
                .show_ui(ui, |ui| {
                    for (name, _) in &d.inputs {
                        ui.selectable_value(&mut self.cfg.input, name.clone(), name);
                    }
                });
            let chans = d.inputs.iter().find(|(n, _)| *n == self.cfg.input).map(|(_, c)| *c).unwrap_or(2);
            egui::ComboBox::from_label("Canal da guitarra")
                .selected_text(format!("{}", self.cfg.input_channel + 1))
                .show_ui(ui, |ui| {
                    for c in 0..chans as usize {
                        ui.selectable_value(&mut self.cfg.input_channel, c, format!("{}", c + 1));
                    }
                });
            egui::ComboBox::from_label("Saída")
                .width(200.0)
                .selected_text(short(&self.cfg.output))
                .show_ui(ui, |ui| {
                    for name in &d.outputs {
                        ui.selectable_value(&mut self.cfg.output, name.clone(), name);
                    }
                });
        }
        egui::ComboBox::from_label("Taxa (Hz)")
            .selected_text(self.cfg.sample_rate.to_string())
            .show_ui(ui, |ui| {
                for sr in [44100, 48000, 88200, 96000] {
                    ui.selectable_value(&mut self.cfg.sample_rate, sr, sr.to_string());
                }
            })
            .response
            .on_hover_text("A maioria dos modelos NAM foi capturada a 48000 Hz.");
        egui::ComboBox::from_label("Buffer")
            .selected_text(if self.cfg.buffer == 0 { "padrão".into() } else { self.cfg.buffer.to_string() })
            .show_ui(ui, |ui| {
                for b in [0u32, 32, 48, 64, 96, 128, 256, 512] {
                    let t = if b == 0 { "padrão".into() } else { b.to_string() };
                    ui.selectable_value(&mut self.cfg.buffer, b, t);
                }
            })
            .response
            .on_hover_text("Menor = menos latência, mais CPU. 64–128 é um bom começo.");
        ui.add(egui::Slider::new(&mut self.cfg.safety, 0..=512).text("Margem"))
            .on_hover_text("Amostras extras entre entrada e saída. Aumente só se ouvir estalos.");
        ui.horizontal(|ui| {
            if ui.button("⟳ Atualizar lista").clicked() {
                self.refresh_devices();
            }
            if self.running.is_some() && self.cfg != before {
                self.start(); // aplica na hora
            }
        });

        ui.separator();
        ui.heading("Mestre");
        let mut ig = self.master.in_gain_db.get();
        if ui.add(egui::Slider::new(&mut ig, -24.0..=24.0).text("Ganho de entrada").suffix(" dB")).changed() {
            self.master.in_gain_db.set(ig);
        }
        let mut og = self.master.out_gain_db.get();
        if ui.add(egui::Slider::new(&mut og, -60.0..=12.0).text("Volume de saída").suffix(" dB")).changed() {
            self.master.out_gain_db.set(og);
        }
        let mut lim = self.master.limiter.load(Ordering::Relaxed);
        if ui.checkbox(&mut lim, "Limitador de proteção").changed() {
            self.master.limiter.store(lim, Ordering::Relaxed);
        }

        ui.separator();
        ui.horizontal(|ui| {
            ui.heading("Afinador");
            let label = if self.show_tuner { "ligado" } else { "desligado" };
            ui.toggle_value(&mut self.show_tuner, label);
        });
        if self.show_tuner {
            match self.tuner.reading {
                Some(r) => {
                    let col = if r.cents.abs() < 3.0 { Color32::LIGHT_GREEN } else if r.cents.abs() < 15.0 { Color32::YELLOW } else { Color32::LIGHT_RED };
                    ui.label(RichText::new(format!("{}{}", r.name(), r.octave)).size(42.0).color(col));
                    ui.label(format!("{:+.1} cents · {:.2} Hz", r.cents, r.hz));
                    ui.add(egui::ProgressBar::new((r.cents / 100.0 + 0.5).clamp(0.0, 1.0)).desired_width(200.0));
                }
                None => {
                    ui.label(RichText::new("—").size(42.0));
                    ui.label("toque uma corda");
                }
            }
        }

        ui.separator();
        ui.heading("Preset");
        ui.text_edit_singleline(&mut self.preset.nome);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Novo").clicked() {
                self.load_preset(Preset { nome: "Novo".into(), blocos: vec![], ..Preset::default() }, None);
            }
            if ui.button("Abrir…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Preset", &["json"]).pick_file() {
                    match Preset::load(&p) {
                        Ok(pr) => self.load_preset(pr, Some(p)),
                        Err(e) => self.error = Some(format!("{e:#}")),
                    }
                }
            }
            if ui.button("Salvar").clicked() {
                let path = self.preset_path.clone().or_else(|| {
                    rfd::FileDialog::new().add_filter("Preset", &["json"]).set_file_name(format!("{}.json", self.preset.nome)).save_file()
                });
                if let Some(p) = path {
                    let pr = self.current_preset();
                    match pr.save(&p) {
                        Ok(()) => {
                            self.status = format!("Preset salvo em {}", p.display());
                            self.preset_path = Some(p);
                        }
                        Err(e) => self.error = Some(format!("{e:#}")),
                    }
                }
            }
            if ui.button("Salvar como…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Preset", &["json"]).set_file_name(format!("{}.json", self.preset.nome)).save_file() {
                    let pr = self.current_preset();
                    if let Err(e) = pr.save(&p) {
                        self.error = Some(format!("{e:#}"));
                    } else {
                        self.preset_path = Some(p);
                    }
                }
            }
        });
    }

    fn ui_chain(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Cadeia de efeitos");
            ui.label("(o sinal passa de cima para baixo)");
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("➕ Amp NAM (.nam)").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Neural Amp Modeler", &["nam"]).pick_file() {
                    self.add_slot(SlotSpec { kind: SlotKind::Nam { arquivo: p }, desligado: false, valores: vec![] });
                }
            }
            if ui.button("➕ Caixa IR (.wav)").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Resposta ao impulso", &["wav"]).pick_file() {
                    self.add_slot(SlotSpec { kind: SlotKind::Ir { arquivo: p }, desligado: false, valores: vec![] });
                }
            }
            if ui.button("➕ Plugin VST3").clicked() {
                let mut dlg = rfd::FileDialog::new().add_filter("VST3", &["vst3"]);
                if let Some(dir) = default_vst3_dir() {
                    dlg = dlg.set_directory(dir);
                }
                // Em Windows/Linux um .vst3 costuma ser uma pasta; aceita as duas formas.
                let picked = if cfg!(target_os = "macos") { dlg.pick_file() } else { dlg.clone().pick_file().or_else(|| dlg.pick_folder()) };
                if let Some(p) = picked {
                    self.add_slot(SlotSpec { kind: SlotKind::Vst3 { arquivo: p, parametros: vec![] }, desligado: false, valores: vec![] });
                }
            }
            ui.menu_button("➕ Efeito nativo", |ui| {
                for k in BuiltinKind::ALL {
                    if ui.button(k.label()).clicked() {
                        self.add_slot(SlotSpec { kind: SlotKind::Nativo { efeito: k }, desligado: false, valores: vec![] });
                        ui.close();
                    }
                }
            });
        });
        ui.add_space(6.0);

        let mut action: Option<(usize, &'static str)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if self.slots.is_empty() {
                ui.label("Cadeia vazia: o som sai limpo. Adicione um amp NAM e uma IR para começar.");
            }
            let n = self.slots.len();
            for i in 0..n {
                let s = &mut self.slots[i];
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let mut on = !s.shared.bypassed();
                        if ui.checkbox(&mut on, "").on_hover_text("Liga/desliga (bypass)").changed() {
                            s.shared.bypass.store(!on, Ordering::Relaxed);
                        }
                        let title = RichText::new(format!("{}. {}", i + 1, s.spec.kind.title())).strong();
                        ui.label(if on { title } else { title.weak() });
                        if let Some(v) = &s.vst {
                            ui.label(RichText::new(format!("{} · latência {} amostras", v.vendor, v.latency)).small().weak());
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("🗑").on_hover_text("Remover").clicked() {
                                action = Some((i, "rm"));
                            }
                            if i + 1 < n && ui.small_button("⬇").clicked() {
                                action = Some((i + 1, "up"));
                            }
                            if i > 0 && ui.small_button("⬆").clicked() {
                                action = Some((i, "up"));
                            }
                        });
                    });
                    if let Some(e) = &s.error {
                        ui.colored_label(Color32::LIGHT_RED, e);
                    }
                    if let Some(w) = &s.warning {
                        ui.colored_label(Color32::YELLOW, w);
                    }
                    slot_params(ui, i, s);
                });
            }
        });
        match action {
            Some((i, "rm")) => self.remove_slot(i),
            Some((i, "up")) => self.swap_up(i),
            _ => {}
        }
    }
}

fn slot_params(ui: &mut egui::Ui, i: usize, s: &mut UiSlot) {
    let defs = s.spec.kind.defs();
    ui.horizontal_wrapped(|ui| {
        for (pi, d) in defs.iter().enumerate() {
            let mut v = s.shared.p(pi);
            let changed = match d.kind {
                ParamKind::Toggle => {
                    let mut b = v > 0.5;
                    let c = ui.checkbox(&mut b, d.name).changed();
                    v = if b { 1.0 } else { 0.0 };
                    c
                }
                ParamKind::Choice(opts) => {
                    let mut idx = v.round() as usize;
                    let r = egui::ComboBox::from_id_salt(("choice", i, pi))
                        .selected_text(opts[idx.min(opts.len() - 1)])
                        .show_ui(ui, |ui| {
                            let mut c = false;
                            for (k, o) in opts.iter().enumerate() {
                                c |= ui.selectable_value(&mut idx, k, *o).changed();
                            }
                            c
                        });
                    v = idx as f32;
                    r.inner.unwrap_or(false)
                }
                ParamKind::Linear | ParamKind::Log => {
                    let suffix = if d.unit.is_empty() { String::new() } else { format!(" {}", d.unit) };
                    ui.add_sized(
                        [260.0, 18.0],
                        egui::Slider::new(&mut v, d.min..=d.max).logarithmic(d.kind == ParamKind::Log).text(d.name).suffix(suffix),
                    )
                    .changed()
                }
            };
            if changed {
                s.shared.params[pi].set(v);
            }
        }
    });

    if let Some(vst) = s.vst.as_mut() {
        let SlotKind::Vst3 { parametros, .. } = &mut s.spec.kind else { return };
        egui::CollapsingHeader::new(format!("Parâmetros do plugin ({})", vst.params.len())).id_salt(("vst", i)).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(260.0).id_salt(("vsts", i)).show(ui, |ui| {
                for p in vst.params.iter_mut() {
                    let mut v = p.value as f32;
                    let mut sl = egui::Slider::new(&mut v, 0.0..=1.0).text(format!("{} {}", p.name, p.unit));
                    if p.steps > 0 {
                        sl = sl.step_by(1.0 / p.steps as f64);
                    }
                    if ui.add(sl).changed() {
                        p.value = v as f64;
                        vst.control.set_parameter(p.id, p.value);
                        match parametros.iter_mut().find(|(id, _)| *id == p.id) {
                            Some(e) => e.1 = p.value,
                            None => parametros.push((p.id, p.value)),
                        }
                    }
                }
            });
        });
    }
}

fn meter(ui: &mut egui::Ui, label: &str, db: f32) {
    let frac = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    let col = if db > -1.0 { Color32::RED } else if db > -12.0 { Color32::YELLOW } else { Color32::from_rgb(80, 200, 120) };
    ui.label(label);
    ui.add(egui::ProgressBar::new(frac).desired_width(110.0).fill(col).text(if db < -59.0 { "-∞".into() } else { format!("{db:.0} dB") }));
}

fn short(s: &str) -> String {
    if s.chars().count() > 34 {
        format!("{}…", s.chars().take(33).collect::<String>())
    } else {
        s.to_string()
    }
}

fn default_vst3_dir() -> Option<PathBuf> {
    let p = if cfg!(windows) {
        PathBuf::from(r"C:\Program Files\Common Files\VST3")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Audio/Plug-Ins/VST3")
    } else {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".vst3"))?
    };
    p.exists().then_some(p)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        egui::Panel::top("top").show_inside(ui, |ui| self.ui_top(ui));
        egui::Panel::left("side").default_size(300.0).resizable(true).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.ui_side(ui));
        });
        egui::CentralPanel::default().show_inside(ui, |ui| self.ui_chain(ui));
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop();
    }
}
