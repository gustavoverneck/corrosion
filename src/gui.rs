//! Interface gráfica (egui). Nada aqui roda na thread de áudio.

use crate::chain::{build_slot, Instrument, Preset, SlotKind, SlotSpec, VstUi};
use crate::dsp::effects::BuiltinKind;
use crate::engine::{self, Cmd, DeviceConfig, DeviceList, Master, Running, Slot, Stats};
use crate::params::{gain_to_db, ParamDef, ParamKind, SlotShared};
use crate::theme::*;
use crate::tuner::Tuner;
use crate::widgets;
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind, UiBuilder};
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
    selected: Option<usize>,
    show_device: bool,
    pending_cfg: DeviceConfig,
    taps: Vec<std::time::Instant>,
    show_editor: bool,
    patterns: Vec<crate::rhythm::Pattern>,
    copy_from: usize,
    show_diag: bool,
    instrument: Instrument,
    /// Pedaleiras das outras abas, guardadas enquanto não estão à vista.
    boards: std::collections::HashMap<Instrument, (Preset, Option<PathBuf>)>,
    transpose: i32,
}

impl App {
    pub fn new(preset: Preset, preset_path: Option<PathBuf>) -> Self {
        let cfg = DeviceConfig::default();
        let preset_instrument = preset.instrumento;
        let preset_transpose = preset.transposicao;
        let master = Arc::new(Master::new(preset.ganho_entrada_db, preset.volume_saida_db));
        match &preset.ritmo {
            Some(r) => r.apply(&master.rhythm),
            // Grade inicial do "Meu ritmo": um rock simples para começar a editar.
            None => master.rhythm.copy_into_custom(&crate::rhythm::builtin_patterns()[1]),
        }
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
            status: "Parado. Confira a placa de som e clique em Ligar.".into(),
            error: None,
            meter_in: -90.0,
            meter_out: -90.0,
            cpu: 0.0,
            limiting: 0.0,
            tuner: Tuner::new(48000.0),
            show_tuner: false,
            selected: None,
            show_device: false,
            pending_cfg: DeviceConfig::default(),
            taps: Vec::new(),
            show_editor: false,
            patterns: crate::rhythm::builtin_patterns(),
            copy_from: 1,
            show_diag: false,
            instrument: preset_instrument,
            boards: std::collections::HashMap::new(),
            transpose: preset_transpose,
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
                    "Tocando a {} Hz, buffer {}, entrada com {} canal(is) e saída com {}.",
                    r.sample_rate,
                    r.buffer.map(|b| b.to_string()).unwrap_or_else(|| "padrão".into()),
                    r.in_channels,
                    r.out_channels
                );
                if let Some(n) = &r.note {
                    self.status = format!("{} {}.", self.status, capitalize(n));
                }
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
        // O pitch shifter soa melhor com o sinal limpo: entra no começo da pedaleira.
        let first = matches!(spec.kind, SlotKind::Nativo { efeito: BuiltinKind::Pitch | BuiltinKind::MicPre });
        let mut ui = UiSlot::idle(spec);
        let idx = if first { 0 } else { self.slots.len() };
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
        self.slots.insert(idx, ui);
        self.selected = Some(idx);
    }

    fn remove_slot(&mut self, i: usize) {
        if self.slots[i].loaded {
            let ei = self.engine_index(i);
            self.send(Cmd::Remove(ei));
        }
        self.selected = match self.selected {
            Some(sel) if sel == i => None,
            Some(sel) if sel > i => Some(sel - 1),
            other => other,
        };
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
        self.selected = match self.selected {
            Some(sel) if sel == i => Some(i - 1),
            Some(sel) if sel == i - 1 => Some(i),
            other => other,
        };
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
            instrumento: self.instrument,
            canal_entrada: Some(self.cfg.input_channel),
            transposicao: self.transpose,
            ganho_entrada_db: self.master.in_gain_db.get(),
            volume_saida_db: self.master.out_gain_db.get(),
            blocos: self.slots.iter().map(|s| s.spec.clone()).collect(),
            ritmo: Some(crate::chain::RhythmPreset::capture(&self.master.rhythm)),
        }
    }

    fn load_preset(&mut self, p: Preset, path: Option<PathBuf>) {
        self.load_preset_with(p, path, true);
    }

    /// Troca de aba: guarda a pedaleira atual e mostra a do outro instrumento.
    /// O ritmo não muda (é compartilhado entre as abas).
    fn switch_instrument(&mut self, to: Instrument) {
        if to == self.instrument {
            return;
        }
        let current = self.current_preset();
        self.boards.insert(self.instrument, (current, self.preset_path.clone()));
        let (next, path) = self.boards.remove(&to).unwrap_or_else(|| (to.default_preset(), None));
        self.instrument = to;
        self.load_preset_with(next, path, false);
        self.status = format!("Pedaleira de {}.", to.label().to_lowercase());
    }

    fn load_preset_with(&mut self, p: Preset, path: Option<PathBuf>, apply_rhythm: bool) {
        let was_running = self.running.is_some();
        self.stop();
        if p.instrumento != self.instrument {
            // Um preset de outro instrumento abre na aba dele.
            let current = self.current_preset();
            self.boards.insert(self.instrument, (current, self.preset_path.clone()));
            self.instrument = p.instrumento;
        }
        if let Some(ch) = p.canal_entrada {
            self.cfg.input_channel = ch;
        }
        self.transpose = p.transposicao;
        self.master.in_gain_db.set(p.ganho_entrada_db);
        self.master.out_gain_db.set(p.volume_saida_db);
        if apply_rhythm {
            if let Some(r) = &p.ritmo {
                r.apply(&self.master.rhythm);
            }
        }
        self.slots = p.blocos.iter().cloned().map(UiSlot::idle).collect();
        self.selected = None;
        self.preset = p;
        self.preset_path = path;
        if was_running {
            self.start();
        }
    }

    // ------------------------------------------------------------ desenho

    fn ui_top(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.set_min_height(64.0);
            ui.label(RichText::new("Corrosion").font(display(30.0)).color(INK));
            ui.add_space(10.0);
            // Abas de instrumento: cada uma com a sua pedaleira.
            let mut switch_to = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for inst in Instrument::ALL {
                    let sel = inst == self.instrument;
                    let text = RichText::new(inst.label()).font(display(16.0)).color(if sel { INK } else { INK_MUTED });
                    let b = egui::Button::new(text).fill(if sel { PLATE_HI } else { Color32::TRANSPARENT }).stroke(Stroke::NONE).min_size(vec2(84.0, 30.0)).corner_radius(6);
                    let r = ui.add(b).on_hover_text(format!("Pedaleira de {}", inst.label().to_lowercase()));
                    if sel {
                        let y = r.rect.bottom() + 2.0;
                        ui.painter().line_segment([pos2(r.rect.left() + 10.0, y), pos2(r.rect.right() - 10.0, y)], Stroke::new(2.0_f32, PATINA));
                    }
                    if r.clicked() && !sel {
                        switch_to = Some(inst);
                    }
                }
            });
            if let Some(to) = switch_to {
                self.switch_instrument(to);
            }
            ui.add_space(10.0);

            let running = self.running.is_some();
            let (txt, fill, fg) = if running { ("Desligar", PLATE, INK) } else { ("Ligar", PATINA, BG) };
            let b = egui::Button::new(RichText::new(txt).font(display(18.0)).color(fg))
                .fill(fill)
                .min_size(vec2(104.0, 36.0))
                .corner_radius(18);
            if ui.add(b).on_hover_text(if running { "Para o áudio" } else { "Abre a placa de som e começa a tocar" }).clicked() {
                if running {
                    self.stop();
                } else {
                    self.start();
                }
            }
            ui.add_space(14.0);

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.add_sized([48.0, 14.0], egui::Label::new(RichText::new("Entrada").small().color(INK_MUTED)));
                    widgets::led_meter(ui, self.meter_in, 170.0);
                });
                ui.horizontal(|ui| {
                    ui.add_sized([48.0, 14.0], egui::Label::new(RichText::new("Saída").small().color(INK_MUTED)));
                    widgets::led_meter(ui, self.meter_out, 170.0);
                });
            });
            ui.add_space(6.0);

            // Ganho de entrada e volume mestre como knobs pequenos.
            const IN_DEF: ParamDef = ParamDef::lin("Ganho", -24.0, 24.0, 0.0, "dB");
            const OUT_DEF: ParamDef = ParamDef::lin("Volume", -60.0, 36.0, -6.0, "dB");
            let mut ig = self.master.in_gain_db.get();
            if widgets::knob(ui, egui::Id::new("m_in"), &IN_DEF, &mut ig, 34.0, PATINA).changed() {
                self.master.in_gain_db.set(ig);
            }
            let mut og = self.master.out_gain_db.get();
            if widgets::knob(ui, egui::Id::new("m_out"), &OUT_DEF, &mut og, 34.0, PATINA).changed() {
                self.master.out_gain_db.set(og);
            }
            ui.add_space(10.0);

            if let Some(r) = &self.running {
                let cb = self.stats.callback_frames.load(Ordering::Relaxed);
                readout(ui, &format!("{:.1} ms", r.latency_ms(self.cfg.safety, cb)), "latência", INK)
                    .on_hover_text("Buffer de entrada + saída + margem. O conversor da placa soma 1–2 ms.");
                let cpu_col = if self.cpu > 0.8 { SIGNAL } else if self.cpu > 0.5 { BRASS } else { INK };
                readout(ui, &format!("{:.0}%", self.cpu * 100.0), "processamento", cpu_col)
                    .on_hover_text("Tempo de processamento dividido pelo tempo disponível em cada buffer. Acima de 100% o som estala.");
                if self.cfg.host.eq_ignore_ascii_case("wasapi") {
                    readout(ui, "WASAPI", "latência alta", BRASS).on_hover_text(
                        "O WASAPI compartilhado do Windows trabalha em blocos de ~10 ms e ignora o buffer escolhido. \
                         Para tocar com latência baixa, use a versão ASIO do Corrosion com o driver ASIO da sua placa \
                         (ou FlexASIO/ASIO4ALL se a placa não tiver um).",
                    );
                }
                let x = self.stats.failures();
                let col = if x > 0 { BRASS } else { INK_MUTED };
                let summary = self.diag_summary();
                let r = ui
                    .vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let b = ui.add(egui::Button::new(RichText::new(x.to_string()).font(display(20.0)).color(col)).frame(false));
                        ui.label(RichText::new("falhas (detalhes)").small().color(INK_MUTED));
                        b
                    })
                    .inner
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(format!("{summary}\n\nClique para ver o diagnóstico completo."));
                if r.clicked() {
                    self.show_diag = true;
                }
                if self.limiting > 0.5 {
                    readout(ui, &format!("−{:.0} dB", self.limiting), "limitador", BRASS)
                        .on_hover_text("O limitador de proteção está reduzindo o volume. Baixe o volume de saída.");
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Placa de som").clicked() {
                    self.pending_cfg = self.cfg.clone();
                    self.show_device = true;
                }
                ui.toggle_value(&mut self.show_tuner, "Afinador");
                let mut mute = self.master.mute.load(Ordering::Relaxed);
                if ui.toggle_value(&mut mute, "Mudo").changed() {
                    self.master.mute.store(mute, Ordering::Relaxed);
                }
                if self.running.is_some() && ui.button("Cortar caudas").on_hover_text("Silencia delays e reverbs e reinicia os efeitos").clicked() {
                    self.send(Cmd::ResetAll);
                }
            });
        });
    }

    fn ui_bottom(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.label(RichText::new("Preset").color(INK_MUTED));
            ui.add(egui::TextEdit::singleline(&mut self.preset.nome).desired_width(200.0));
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
                    self.save_to(p);
                }
            }
            if ui.button("Salvar como…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Preset", &["json"]).set_file_name(format!("{}.json", self.preset.nome)).save_file() {
                    self.save_to(p);
                }
            }
            if ui.button("Novo").on_hover_text("Começa uma pedaleira vazia").clicked() {
                self.load_preset(Preset { nome: "Novo".into(), blocos: vec![], ..Preset::default() }, None);
            }
            ui.separator();
            if let Some(e) = self.error.clone() {
                ui.label(RichText::new(e).color(SIGNAL));
                if ui.small_button("Dispensar").clicked() {
                    self.error = None;
                }
            } else {
                ui.label(RichText::new(&self.status).color(INK_MUTED));
            }
        });
    }

    fn save_to(&mut self, p: PathBuf) {
        let pr = self.current_preset();
        match pr.save(&p) {
            Ok(()) => {
                self.status = format!("Preset salvo em {}", p.display());
                self.preset_path = Some(p);
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn ui_tuner(&mut self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 92.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 10.0, PANEL);
        let reading = self.tuner.reading;
        let transpose = self.transpose;
        let (note, col) = match reading {
            Some(r) => {
                let c = if r.cents.abs() < 3.0 { PATINA } else if r.cents.abs() < 15.0 { BRASS } else { SIGNAL };
                (r.transposed(transpose), c)
            }
            None => ("–".into(), INK_MUTED),
        };
        p.text(pos2(rect.left() + 70.0, rect.center().y), Align2::CENTER_CENTER, note, display(54.0), col);
        // Escala de −50 a +50 cents.
        let scale = Rect::from_min_max(pos2(rect.left() + 150.0, rect.top() + 22.0), pos2(rect.right() - 170.0, rect.bottom() - 26.0));
        for c in (-50..=50).step_by(5) {
            let x = scale.left() + scale.width() * (c as f32 + 50.0) / 100.0;
            let h = if c == 0 { scale.height() } else if c % 25 == 0 { scale.height() * 0.6 } else { scale.height() * 0.3 };
            let tick = if c == 0 { PATINA } else { PLATE_HI };
            p.line_segment([pos2(x, scale.center().y - h / 2.0), pos2(x, scale.center().y + h / 2.0)], Stroke::new(if c == 0 { 2.0_f32 } else { 1.0 }, tick));
        }
        for c in [-50, -25, 25, 50] {
            let x = scale.left() + scale.width() * (c as f32 + 50.0) / 100.0;
            p.text(pos2(x, scale.bottom() + 4.0), Align2::CENTER_TOP, format!("{c:+}"), FontId::proportional(11.5), INK_MUTED);
        }
        if let Some(r) = reading {
            let x = scale.left() + scale.width() * (r.cents.clamp(-50.0, 50.0) + 50.0) / 100.0;
            p.line_segment([pos2(x, scale.top() - 6.0), pos2(x, scale.bottom() + 2.0)], Stroke::new(3.0_f32, col));
            p.circle_filled(pos2(x, scale.top() - 6.0), 4.0, col);
            p.text(
                pos2(rect.right() - 85.0, rect.center().y - 10.0),
                Align2::CENTER_CENTER,
                format!("{:+.1} cents", r.cents),
                display(20.0),
                col,
            );
            p.text(pos2(rect.right() - 85.0, rect.center().y + 14.0), Align2::CENTER_CENTER, format!("{:.2} Hz", r.hz), FontId::proportional(13.0), INK_MUTED);
        } else {
            let msg = if self.running.is_some() { "Toque uma corda solta" } else { "Ligue o áudio para afinar" };
            p.text(pos2(rect.right() - 85.0, rect.center().y), Align2::CENTER_CENTER, msg, FontId::proportional(13.0), INK_MUTED);
        }
        if self.instrument == Instrument::Sax {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Afinador mostra a nota").small().color(INK_MUTED));
                let opts: [(i32, &str); 3] = [(0, "de concerto (Dó)"), (2, "escrita para sax em Sib (soprano, tenor)"), (9, "escrita para sax em Mib (alto, barítono)")];
                let cur = opts.iter().find(|o| o.0 == self.transpose).map(|o| o.1).unwrap_or(opts[0].1);
                egui::ComboBox::from_id_salt("transpose").width(300.0).selected_text(cur).show_ui(ui, |ui| {
                    for (v, label) in opts {
                        ui.selectable_value(&mut self.transpose, v, label);
                    }
                });
            });
        }
        ui.add_space(10.0);
    }

    fn ui_board(&mut self, ui: &mut egui::Ui) {
        let mut action: Option<(usize, Act)> = None;
        let mut add: Option<SlotSpec> = None;
        let in_db = self.meter_in;
        let out_db = self.meter_out;
        let board_h = 344.0;
        let (board_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), board_h), Sense::hover());
        ui.painter().rect_filled(board_rect, 12.0, WELL);
        // Trilhos da pedaleira.
        for y in [board_rect.top() + 26.0, board_rect.bottom() - 26.0] {
            ui.painter().line_segment([pos2(board_rect.left() + 12.0, y), pos2(board_rect.right() - 12.0, y)], Stroke::new(1.0_f32, dim(INK, 0.04)));
        }
        let mut board_ui = ui.new_child(UiBuilder::new().max_rect(board_rect.shrink2(vec2(14.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
        egui::ScrollArea::horizontal().id_salt("board").auto_shrink([false, false]).show(&mut board_ui, |ui| {
            ui.spacing_mut().item_spacing.x = 30.0; // espaço do cabo
            ui.set_min_height(board_h);
            let mut jacks: Vec<(egui::Pos2, egui::Pos2)> = Vec::new();

            let r = input_terminal(ui, in_db, &self.master);
            jacks.push((r.left_center(), pos2(r.right(), r.center().y)));

            let n = self.slots.len();
            for i in 0..n {
                let selected = self.selected == Some(i);
                let (r, act) = pedal(ui, i, &mut self.slots[i], selected);
                jacks.push((pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)));
                if let Some(a) = act {
                    action = Some((i, a));
                }
            }

            let r = self.add_slot_button(ui, &mut add);
            jacks.push((pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)));

            let r = terminal(ui, "Saída", out_db);
            jacks.push((pos2(r.left(), r.center().y), r.right_center()));

            let p = ui.painter();
            for w in jacks.windows(2) {
                let (a, b) = (w[0].1, w[1].0);
                widgets::cable(p, a + vec2(2.0, 0.0), b - vec2(2.0, 0.0));
                widgets::jack(p, a);
                widgets::jack(p, b);
            }
        });

        if self.master.bypass_all.load(Ordering::Relaxed) {
            let veil = Rect::from_min_max(pos2(board_rect.left() + 112.0, board_rect.top()), board_rect.right_bottom());
            let p = ui.painter();
            p.rect_filled(veil, 12.0, dim(WELL, 0.72));
            let banner = Rect::from_center_size(veil.center(), vec2(380.0, 64.0));
            p.rect_filled(banner, 10.0, PANEL);
            p.rect_stroke(banner, 10.0, Stroke::new(1.0_f32, BRASS), StrokeKind::Inside);
            p.text(banner.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, "Som direto", display(20.0), BRASS);
            p.text(banner.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, "Efeitos desligados. Use o footswitch da Entrada para voltar.", FontId::proportional(12.5), INK_MUTED);
        }
        if let Some(spec) = add {
            self.add_slot(spec);
        }
        match action {
            Some((i, Act::Select)) => self.selected = if self.selected == Some(i) { None } else { Some(i) },
            Some((i, Act::Toggle)) => {
                let s = &self.slots[i].shared;
                s.bypass.store(!s.bypassed(), Ordering::Relaxed);
            }
            None => {}
        }
    }

    fn add_slot_button(&mut self, ui: &mut egui::Ui, add: &mut Option<SlotSpec>) -> Rect {
        let instrument = self.instrument;
        let btn = egui::Button::new(RichText::new("+\nAdicionar").font(display(18.0)).color(INK_MUTED))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.5_f32, PLATE_HI))
            .corner_radius(10)
            .min_size(vec2(120.0, 300.0));
        let resp = egui::containers::menu::MenuButton::from_button(btn).ui(ui, |ui| {
            ui.set_min_width(220.0);
            ui.label(RichText::new("De arquivo").small().color(INK_MUTED));
            if ui.button("Amp NAM (.nam)").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Neural Amp Modeler", &["nam"]).pick_file() {
                    *add = Some(SlotSpec { kind: SlotKind::Nam { arquivo: p }, desligado: false, valores: vec![] });
                }
                ui.close();
            }
            if ui.button("Caixa por IR (.wav)").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Resposta ao impulso", &["wav"]).pick_file() {
                    *add = Some(SlotSpec { kind: SlotKind::Ir { arquivo: p }, desligado: false, valores: vec![] });
                }
                ui.close();
            }
            if ui.button("Plugin VST3").clicked() {
                let mut dlg = rfd::FileDialog::new().add_filter("VST3", &["vst3"]);
                if let Some(dir) = default_vst3_dir() {
                    dlg = dlg.set_directory(dir);
                }
                let picked = if cfg!(target_os = "macos") { dlg.pick_file() } else { dlg.clone().pick_file().or_else(|| dlg.pick_folder()) };
                if let Some(p) = picked {
                    *add = Some(SlotSpec { kind: SlotKind::Vst3 { arquivo: p, parametros: vec![] }, desligado: false, valores: vec![] });
                }
                ui.close();
            }
            ui.separator();
            ui.label(RichText::new("Efeitos do Corrosion").small().color(INK_MUTED));
            use BuiltinKind::*;
            let order: &[BuiltinKind] = match instrument {
                Instrument::Sax => &[MicPre, SmartHarmony, Harmony, Doubler, Radio, Gate, Compressor, Eq, Chorus, Delay, Reverb, Pitch, Drive, Gain, CabSim],
                Instrument::Guitarra => &[Pitch, Gate, Compressor, Drive, Eq, CabSim, Chorus, Delay, Reverb, Gain, SmartHarmony, Harmony, Doubler, Radio, MicPre],
            };
            for &k in order {
                if ui.button(k.label()).clicked() {
                    *add = Some(SlotSpec { kind: SlotKind::Nativo { efeito: k }, desligado: false, valores: vec![] });
                    ui.close();
                }
            }
        });
        resp.0.rect
    }

    fn ui_inspector(&mut self, ui: &mut egui::Ui) {
        let Some(i) = self.selected.filter(|&i| i < self.slots.len()) else {
            ui.add_space(18.0);
            let msg = if self.slots.is_empty() {
                "A pedaleira está vazia: o som sai limpo. Use Adicionar para colocar efeitos."
            } else {
                "Clique num pedal para ver todos os controles dele."
            };
            ui.label(RichText::new(msg).color(INK_MUTED));
            return;
        };
        let n = self.slots.len();
        let mut act: Option<&str> = None;
        {
            let s = &mut self.slots[i];
            let (accent, kind_label) = category(&s.spec.kind);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(6.0, 30.0), Sense::hover());
                ui.painter().rect_filled(r, 3.0, accent);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(pedal_name(&s.spec.kind)).font(display(24.0)));
                    let mut sub = kind_label.to_string();
                    if let Some(v) = &s.vst {
                        sub = format!("{sub} de {}, latência própria de {} amostras", v.vendor, v.latency);
                    }
                    ui.label(RichText::new(sub).small().color(INK_MUTED));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Remover").clicked() {
                        act = Some("rm");
                    }
                    if ui.add_enabled(i + 1 < n, egui::Button::new("Mover para a direita")).clicked() {
                        act = Some("right");
                    }
                    if ui.add_enabled(i > 0, egui::Button::new("Mover para a esquerda")).clicked() {
                        act = Some("left");
                    }
                    let mut on = !s.shared.bypassed();
                    if widgets::toggle(ui, &mut on, "", accent).changed() {
                        s.shared.bypass.store(!on, Ordering::Relaxed);
                    }
                    ui.label(if on { "Ligado" } else { "Desligado" });
                });
            });
            if let Some(e) = &s.error {
                ui.label(RichText::new(e).color(SIGNAL));
            }
            if let Some(w) = &s.warning {
                ui.label(RichText::new(w).color(BRASS));
            }
            ui.add_space(8.0);
            egui::ScrollArea::vertical().id_salt("inspector").show(ui, |ui| {
                inspector_params(ui, i, s, accent);
            });
        }
        match act {
            Some("rm") => self.remove_slot(i),
            Some("left") => self.swap_up(i),
            Some("right") => self.swap_up(i + 1),
            _ => {}
        }
    }

    // ------------------------------------------------------------ ritmo e looper

    fn tap_tempo(&mut self) {
        let now = std::time::Instant::now();
        if self.taps.last().is_some_and(|t| now.duration_since(*t).as_secs_f32() > 2.0) {
            self.taps.clear();
        }
        self.taps.push(now);
        if self.taps.len() > 5 {
            self.taps.remove(0);
        }
        if self.taps.len() >= 2 {
            let span = now.duration_since(self.taps[0]).as_secs_f32();
            let bpm = 60.0 * (self.taps.len() - 1) as f32 / span;
            self.master.rhythm.bpm.set(bpm.round().clamp(30.0, 320.0));
        }
    }

    fn looper_cmd(&self, cmd: u32) {
        self.master.rhythm.loop_cmd.store(cmd, Ordering::Relaxed);
    }

    fn ui_rhythm(&mut self, ui: &mut egui::Ui) {
        use crate::rhythm::*;
        let rc = self.master.rhythm.clone();
        let running_audio = self.running.is_some();
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.spacing_mut().slider_width = 70.0;

        // ---- linha 1: tempo, metrônomo, bateria
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.add_sized([64.0, 20.0], egui::Label::new(RichText::new("Ritmo").font(display(18.0))));
            let playing = rc.running.load(Ordering::Relaxed);
            let (txt, fill, fg) = if playing { ("Parar", PLATE, INK) } else { ("Tocar", PATINA, BG) };
            let b = egui::Button::new(RichText::new(txt).color(fg)).fill(fill).min_size(vec2(70.0, 28.0)).corner_radius(14);
            if ui.add_enabled(running_audio, b).on_disabled_hover_text("Ligue o áudio primeiro").clicked() {
                rc.running.store(!playing, Ordering::Relaxed);
            }
            let mut bpm = rc.bpm.get();
            if ui
                .add(egui::DragValue::new(&mut bpm).range(30.0..=320.0).speed(0.4).fixed_decimals(0).suffix(" BPM"))
                .on_hover_text("Arraste ou clique para digitar")
                .changed()
            {
                rc.bpm.set(bpm);
            }
            if ui.button("Tap").on_hover_text("Clique no ritmo da música (3 ou 4 vezes) para acertar o BPM").clicked() {
                self.tap_tempo();
            }
            // LEDs dos tempos do compasso
            let beats = rc.beats_in_bar.load(Ordering::Relaxed).clamp(1, 12) as usize;
            let cur = rc.beat.load(Ordering::Relaxed) as usize;
            let (rect, _) = ui.allocate_exact_size(vec2(beats as f32 * 16.0, 20.0), Sense::hover());
            for b in 0..beats {
                let c = pos2(rect.left() + 8.0 + b as f32 * 16.0, rect.center().y);
                let lit = playing && b == cur;
                let col = if b == 0 { BRASS } else { PATINA };
                if lit {
                    ui.painter().circle_filled(c, 8.0, dim(col, 0.25));
                }
                ui.painter().circle_filled(c, 5.0, if lit { col } else { dim(col, 0.18) });
            }
            ui.separator();

            let mut metro = rc.metro_on.load(Ordering::Relaxed);
            if ui.toggle_value(&mut metro, "Metrônomo").changed() {
                rc.metro_on.store(metro, Ordering::Relaxed);
            }
            let mut mb = rc.metro_beats.load(Ordering::Relaxed);
            egui::ComboBox::from_id_salt("compasso").width(58.0).selected_text(format!("{mb}/4")).show_ui(ui, |ui| {
                for b in 2..=7u32 {
                    ui.selectable_value(&mut mb, b, format!("{b}/4"));
                }
            });
            rc.metro_beats.store(mb, Ordering::Relaxed);
            let mut mdb = rc.metro_db.get();
            ui.label(RichText::new("Vol.").small().color(INK_MUTED));
            if ui.add(egui::Slider::new(&mut mdb, -40.0..=6.0).show_value(false)).on_hover_text("Volume do metrônomo").changed() {
                rc.metro_db.set(mdb);
            }
            ui.separator();

            let mut drums = rc.drums_on.load(Ordering::Relaxed);
            if ui.toggle_value(&mut drums, "Bateria").changed() {
                rc.drums_on.store(drums, Ordering::Relaxed);
            }
            let mut p = rc.pattern.load(Ordering::Relaxed) as usize;
            let name = self.patterns.get(p).map(|x| x.name).unwrap_or("Meu ritmo");
            egui::ComboBox::from_id_salt("estilo").width(120.0).selected_text(name).show_ui(ui, |ui| {
                for (i, pat) in self.patterns.iter().enumerate() {
                    ui.selectable_value(&mut p, i, pat.name);
                }
                ui.separator();
                ui.selectable_value(&mut p, self.patterns.len(), "Meu ritmo");
            });
            rc.pattern.store(p as u32, Ordering::Relaxed);
            let mut k = rc.kit.load(Ordering::Relaxed) as usize;
            egui::ComboBox::from_id_salt("kit").width(96.0).selected_text(KITS[k.min(KITS.len() - 1)]).show_ui(ui, |ui| {
                for (i, n) in KITS.iter().enumerate() {
                    ui.selectable_value(&mut k, i, *n);
                }
            });
            rc.kit.store(k as u32, Ordering::Relaxed);
            let mut ddb = rc.drums_db.get();
            ui.label(RichText::new("Vol.").small().color(INK_MUTED));
            if ui.add(egui::Slider::new(&mut ddb, -40.0..=6.0).show_value(false)).on_hover_text("Volume da bateria").changed() {
                rc.drums_db.set(ddb);
            }
            if ui.button("Criar meu ritmo").clicked() {
                self.show_editor = true;
            }
        });

        // ---- linha 2: looper
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.add_sized([64.0, 20.0], egui::Label::new(RichText::new("Looper").font(display(18.0))));
            let st = LoopState::from_u32(rc.loop_state.load(Ordering::Relaxed));
            let (label, fill, fg, tip) = match st {
                LoopState::Empty => ("Gravar", SIGNAL, INK, "Começa a gravar a primeira camada"),
                LoopState::Armed => ("Aguardando o 1", dim(SIGNAL, 0.5), INK, "Começa a gravar no próximo tempo 1. Clique para cancelar"),
                LoopState::Recording => ("Fechar loop", SIGNAL, INK, "Termina a gravação e começa a repetir"),
                LoopState::Closing => ("Fechando no 1…", dim(SIGNAL, 0.5), INK, "O loop fecha no próximo tempo 1"),
                LoopState::Playing => ("Sobrepor", BRASS, BG, "Grava uma nova camada por cima (overdub)"),
                LoopState::Overdub | LoopState::Preparing => ("Parar de sobrepor", BRASS, BG, "Mantém a camada e volta a só tocar"),
                LoopState::Stopped => ("Tocar loop", PATINA, BG, "Toca o loop desde o começo"),
            };
            let b = egui::Button::new(RichText::new(label).color(fg)).fill(fill).min_size(vec2(140.0, 28.0)).corner_radius(14);
            if ui.add_enabled(running_audio, b).on_hover_text(format!("{tip} (atalho: Espaço)")).on_disabled_hover_text("Ligue o áudio primeiro").clicked() {
                self.looper_cmd(CMD_MAIN);
            }
            let has_loop = !matches!(st, LoopState::Empty | LoopState::Armed);
            if ui.add_enabled(has_loop && st != LoopState::Stopped, egui::Button::new("Parar")).clicked() {
                self.looper_cmd(CMD_STOP);
            }
            if ui
                .add_enabled(rc.can_undo.load(Ordering::Relaxed), egui::Button::new("Desfazer camada"))
                .on_hover_text("Remove a última camada sobreposta")
                .clicked()
            {
                self.looper_cmd(CMD_UNDO);
            }
            if ui.add_enabled(has_loop, egui::Button::new("Apagar")).clicked() {
                self.looper_cmd(CMD_CLEAR);
            }
            // Barra de progresso do loop
            let sr = self.running.as_ref().map(|r| r.sample_rate).unwrap_or(48000) as f32;
            let len = rc.loop_len.load(Ordering::Relaxed) as f32;
            let pos = rc.loop_pos.load(Ordering::Relaxed) as f32;
            let layers = rc.loop_layers.load(Ordering::Relaxed);
            let (frac, text) = match st {
                LoopState::Empty => (0.0, "Vazio".to_string()),
                LoopState::Armed => (0.0, "Esperando o tempo 1".to_string()),
                LoopState::Recording | LoopState::Closing => (1.0, format!("Gravando: {:.1} s", len / sr)),
                _ => (
                    if len > 0.0 { pos / len } else { 0.0 },
                    format!("{:.1} s de {:.1} s · {} {}", pos / sr, len / sr, layers, if layers == 1 { "camada" } else { "camadas" }),
                ),
            };
            let col = match st {
                LoopState::Recording | LoopState::Closing => SIGNAL,
                LoopState::Overdub | LoopState::Preparing => BRASS,
                _ => PATINA,
            };
            ui.add(egui::ProgressBar::new(frac).desired_width(300.0).fill(dim(col, 0.7)).text(text));
            let mut ldb = rc.loop_db.get();
            ui.label(RichText::new("Volume").small().color(INK_MUTED));
            if ui.add(egui::Slider::new(&mut ldb, -40.0..=6.0).show_value(false)).changed() {
                rc.loop_db.set(ldb);
            }
            let mut sync = rc.loop_sync.load(Ordering::Relaxed);
            if ui
                .checkbox(&mut sync, "Alinhar ao compasso")
                .on_hover_text("Com o ritmo tocando, a gravação começa e termina no tempo 1, e o loop fica com compassos inteiros")
                .changed()
            {
                rc.loop_sync.store(sync, Ordering::Relaxed);
            }
        });
    }

    fn ui_editor(&mut self, ctx: &egui::Context) {
        use crate::rhythm::*;
        if !self.show_editor {
            return;
        }
        let rc = self.master.rhythm.clone();
        let mut open = true;
        egui::Window::new(RichText::new("Meu ritmo").font(display(20.0))).open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Compasso");
                let mut beats = rc.custom_beats.load(Ordering::Relaxed);
                egui::ComboBox::from_id_salt("ed_beats").width(60.0).selected_text(format!("{beats}/4")).show_ui(ui, |ui| {
                    for b in 2..=7u32 {
                        ui.selectable_value(&mut beats, b, format!("{b}/4"));
                    }
                });
                rc.custom_beats.store(beats, Ordering::Relaxed);
                ui.label("Cada tempo dividido em");
                let mut spb = if rc.custom_spb.load(Ordering::Relaxed) == 3 { 1 } else { 0 };
                if widgets::segmented(ui, &["4 (semicolcheias)", "3 (tercinas)"], &mut spb, PATINA) {
                    rc.custom_spb.store(if spb == 1 { 3 } else { 4 }, Ordering::Relaxed);
                }
                let mut bpm = rc.bpm.get();
                if ui.add(egui::DragValue::new(&mut bpm).range(30.0..=320.0).speed(0.4).fixed_decimals(0).suffix(" BPM")).changed() {
                    rc.bpm.set(bpm);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Começar a partir de");
                egui::ComboBox::from_id_salt("ed_copy").width(130.0).selected_text(self.patterns[self.copy_from].name).show_ui(ui, |ui| {
                    for (i, p) in self.patterns.iter().enumerate() {
                        ui.selectable_value(&mut self.copy_from, i, p.name);
                    }
                });
                if ui.button("Copiar").on_hover_text("Substitui a grade pelo estilo escolhido").clicked() {
                    rc.copy_into_custom(&self.patterns[self.copy_from]);
                }
                if ui.button("Limpar grade").clicked() {
                    for i in 0..NUM_INST {
                        for s in 0..MAX_STEPS {
                            rc.set_cell(i, s, 0);
                        }
                    }
                }
                let listening = rc.running.load(Ordering::Relaxed) && rc.drums_on.load(Ordering::Relaxed) && rc.pattern.load(Ordering::Relaxed) as usize == self.patterns.len();
                let label = if listening { "Parar" } else { "Ouvir" };
                if ui.add_enabled(self.running.is_some(), egui::Button::new(RichText::new(label).color(BG)).fill(PATINA)).on_disabled_hover_text("Ligue o áudio primeiro").clicked() {
                    if listening {
                        rc.running.store(false, Ordering::Relaxed);
                    } else {
                        rc.pattern.store(self.patterns.len() as u32, Ordering::Relaxed);
                        rc.drums_on.store(true, Ordering::Relaxed);
                        rc.running.store(true, Ordering::Relaxed);
                    }
                }
            });
            ui.add_space(6.0);

            // Grade: uma linha por instrumento, uma coluna por passo.
            let steps = rc.custom_steps().min(MAX_STEPS);
            let spb = rc.custom_spb.load(Ordering::Relaxed).max(1) as usize;
            let playing_here = rc.running.load(Ordering::Relaxed) && rc.pattern.load(Ordering::Relaxed) as usize == self.patterns.len();
            let cur = rc.step.load(Ordering::Relaxed) as usize;
            let cell = 24.0;
            let label_w = 118.0;
            let beat_gap = 6.0;
            let width = label_w + steps as f32 * (cell + 2.0) + (steps / spb) as f32 * beat_gap;
            // números dos tempos
            let (hdr, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
            for s in (0..steps).step_by(spb) {
                let x = hdr.left() + label_w + s as f32 * (cell + 2.0) + (s / spb) as f32 * beat_gap + cell / 2.0;
                ui.painter().text(pos2(x, hdr.center().y), Align2::CENTER_CENTER, format!("{}", s / spb + 1), display(14.0), INK_MUTED);
            }
            for inst in 0..NUM_INST {
                let (row, _) = ui.allocate_exact_size(vec2(width, cell + 2.0), Sense::hover());
                ui.painter().text(pos2(row.left(), row.center().y), Align2::LEFT_CENTER, INST_NAMES[inst], FontId::proportional(14.0), INK);
                for s in 0..steps {
                    let x = row.left() + label_w + s as f32 * (cell + 2.0) + (s / spb) as f32 * beat_gap;
                    let r = Rect::from_min_size(pos2(x, row.top() + 1.0), vec2(cell, cell));
                    let id = egui::Id::new(("cell", inst, s));
                    let resp = ui.interact(r, id, Sense::click());
                    let mut v = rc.cell(inst, s);
                    if resp.clicked() {
                        // vazio → normal → acento → fantasma → vazio
                        v = match v {
                            0 => 2,
                            2 => 3,
                            3 => 1,
                            _ => 0,
                        };
                        rc.set_cell(inst, s, v);
                    }
                    if resp.secondary_clicked() {
                        v = 0;
                        rc.set_cell(inst, s, 0);
                    }
                    let p = ui.painter();
                    let on_beat = s % spb == 0;
                    let bg = if playing_here && s == cur { dim(PATINA, 0.35) } else if on_beat { PLATE_HI } else { PLATE };
                    p.rect_filled(r, 4.0, bg);
                    if resp.hovered() {
                        p.rect_stroke(r, 4.0, Stroke::new(1.0_f32, PATINA), StrokeKind::Inside);
                    }
                    let c = r.center();
                    match v {
                        1 => {
                            p.circle_stroke(c, 5.5, Stroke::new(1.5_f32, INK_MUTED));
                        }
                        2 => {
                            p.circle_filled(c, 6.0, INK);
                        }
                        3 => {
                            p.circle_filled(c, 8.5, BRASS);
                            p.circle_filled(c, 4.0, BG);
                        }
                        _ => {}
                    }
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let legend = |ui: &mut egui::Ui, v: u8, text: &str| {
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                    let c = r.center();
                    let p = ui.painter();
                    match v {
                        1 => {
                            p.circle_stroke(c, 5.5, Stroke::new(1.5_f32, INK_MUTED));
                        }
                        2 => {
                            p.circle_filled(c, 6.0, INK);
                        }
                        _ => {
                            p.circle_filled(c, 8.5, BRASS);
                            p.circle_filled(c, 4.0, BG);
                        }
                    }
                    ui.label(RichText::new(text).small().color(INK_MUTED));
                };
                legend(ui, 2, "normal");
                legend(ui, 3, "acento");
                legend(ui, 1, "fantasma (bem fraco)");
                ui.label(RichText::new("Clique para alternar · botão direito apaga").small().color(INK_MUTED));
            });
        });
        self.show_editor = open;
    }

    fn diag_summary(&self) -> String {
        let d = &self.stats.diag;
        let g = |a: &std::sync::atomic::AtomicU32| a.load(Ordering::Relaxed);
        format!(
            "Falhas audíveis (contadas após o 1º segundo):\n  faltou som da entrada: {}\n  saída ficou sem dados: {}\n  Windows perdeu dados da captura: {}",
            g(&d.in_short),
            g(&d.out_dry),
            g(&d.cap_discont)
        )
    }

    fn diag_report(&self) -> String {
        let d = &self.stats.diag;
        let g = |a: &std::sync::atomic::AtomicU32| a.load(Ordering::Relaxed);
        let min_pad = g(&d.min_pad);
        let mut r = String::new();
        r += &format!("Corrosion {} — diagnóstico de áudio\n", env!("CARGO_PKG_VERSION"));
        r += &format!("Driver: {}\nEntrada: {} (canal {})\nSaída: {}\n", self.cfg.host, self.cfg.input, self.cfg.input_channel + 1, self.cfg.output);
        r += &format!("Buffer pedido: {}  Margem: {}\n", self.cfg.buffer, self.cfg.safety);
        if let Some(run) = &self.running {
            r += &format!("Taxa: {} Hz  Bloco: {}\n", run.sample_rate, self.stats.callback_frames.load(Ordering::Relaxed));
            if let Some(n) = &run.note {
                r += &format!("Modo: {n}\n");
            }
        }
        r += &format!("Períodos: entrada {}  saída {}  fila alvo {}\n", g(&d.period_in), g(&d.period_out), g(&d.target));
        r += "\nFalhas audíveis\n";
        r += &format!("  faltou som da entrada: {}\n", g(&d.in_short));
        r += &format!("  saída ficou sem dados: {}\n", g(&d.out_dry));
        r += &format!("  Windows perdeu dados da captura: {}\n", g(&d.cap_discont));
        r += "\nEventos que não são falhas\n";
        r += &format!("  fila de saída zerou, mas foi reabastecida a tempo: {}\n", g(&d.out_low));
        r += &format!("  correções de relógio (descartes / complementos): {} / {}\n", g(&d.resync_drop), g(&d.resync_insert));
        r += &format!("  blocos processados com atraso: {}\n", g(&d.late));
        r += "\nTempos\n";
        r += &format!("  maior tempo de processamento de um bloco: {:.2} ms\n", g(&d.max_proc_us) as f32 / 1000.0);
        r += &format!("  maior intervalo entre acordares da thread de áudio: {:.2} ms\n", g(&d.max_gap_us) as f32 / 1000.0);
        r += &format!("  menor nível da fila de saída: {}\n", if min_pad == u32::MAX { "—".to_string() } else { format!("{min_pad} amostras") });
        r
    }

    fn ui_diag_window(&mut self, ctx: &egui::Context) {
        if !self.show_diag {
            return;
        }
        let mut open = true;
        let report = self.diag_report();
        egui::Window::new(RichText::new("Diagnóstico de áudio").font(display(20.0)))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.label(RichText::new(&report).monospace().size(12.5));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("Copiar diagnóstico").color(BG)).fill(PATINA)).clicked() {
                        ctx.copy_text(report.clone());
                        self.status = "Diagnóstico copiado. Cole na conversa para análise.".into();
                    }
                    if ui.button("Zerar contadores").clicked() {
                        let d = &self.stats.diag;
                        for c in [&d.in_short, &d.out_dry, &d.out_low, &d.cap_discont, &d.resync_drop, &d.resync_insert, &d.late, &d.max_proc_us, &d.max_gap_us] {
                            c.store(0, Ordering::Relaxed);
                        }
                        d.reset_minpad();
                    }
                });
                ui.label(
                    RichText::new("Os contadores começam depois do primeiro segundo com o áudio ligado.").small().color(INK_MUTED),
                );
            });
        self.show_diag = open;
    }

    fn ui_device_window(&mut self, ctx: &egui::Context) {
        if !self.show_device {
            return;
        }
        let mut open = true;
        let mut apply = false;
        egui::Window::new(RichText::new("Placa de som").font(display(20.0)))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::RIGHT_TOP, vec2(-16.0, 80.0))
            .show(ctx, |ui| {
                let c = &mut self.pending_cfg;
                let host_before = c.host.clone();
                egui::Grid::new("dev").num_columns(2).spacing([14.0, 10.0]).show(ui, |ui| {
                    ui.label("Driver");
                    egui::ComboBox::from_id_salt("host").width(260.0).selected_text(c.host.clone()).show_ui(ui, |ui| {
                        for h in &self.hosts {
                            ui.selectable_value(&mut c.host, h.clone(), h);
                        }
                    });
                    ui.end_row();
                    if let Some(d) = &self.devices {
                        ui.label("Entrada");
                        egui::ComboBox::from_id_salt("in").width(260.0).selected_text(short(&c.input)).show_ui(ui, |ui| {
                            for (name, _) in &d.inputs {
                                ui.selectable_value(&mut c.input, name.clone(), name);
                            }
                        });
                        ui.end_row();
                        let chans = d.inputs.iter().find(|(n, _)| *n == c.input).map(|(_, ch)| *ch).unwrap_or(2);
                        ui.label("Canal do instrumento");
                        egui::ComboBox::from_id_salt("ch").width(260.0).selected_text(format!("Entrada {}", c.input_channel + 1)).show_ui(ui, |ui| {
                            for k in 0..chans as usize {
                                ui.selectable_value(&mut c.input_channel, k, format!("Entrada {}", k + 1));
                            }
                        });
                        ui.end_row();
                        ui.label("Saída");
                        egui::ComboBox::from_id_salt("out").width(260.0).selected_text(short(&c.output)).show_ui(ui, |ui| {
                            for name in &d.outputs {
                                ui.selectable_value(&mut c.output, name.clone(), name);
                            }
                        });
                        ui.end_row();
                    }
                    ui.label("Taxa de amostragem");
                    egui::ComboBox::from_id_salt("sr").width(260.0).selected_text(format!("{} Hz", c.sample_rate)).show_ui(ui, |ui| {
                        for sr in [44100, 48000, 88200, 96000] {
                            ui.selectable_value(&mut c.sample_rate, sr, format!("{sr} Hz"));
                        }
                    });
                    ui.end_row();
                    ui.label("Buffer");
                    egui::ComboBox::from_id_salt("buf")
                        .width(260.0)
                        .selected_text(if c.buffer == 0 { "Padrão do driver".into() } else { format!("{} amostras", c.buffer) })
                        .show_ui(ui, |ui| {
                            for b in [0u32, 32, 48, 64, 96, 128, 256, 512] {
                                let t = if b == 0 { "Padrão do driver".into() } else { format!("{b} amostras") };
                                ui.selectable_value(&mut c.buffer, b, t);
                            }
                        });
                    ui.end_row();
                    ui.label("Margem");
                    ui.add(egui::Slider::new(&mut c.safety, 0..=512).suffix(" amostras"));
                    ui.end_row();
                });
                ui.add_space(4.0);
                if c.host.contains("exclusivo") {
                    ui.label(RichText::new("No modo exclusivo, outros programas (Discord, navegador, jogos) ficam sem som nesta placa enquanto o Corrosion estiver ligado.").small().color(BRASS));
                } else if c.host.contains("baixa latência") {
                    ui.label(RichText::new("Pede ao Windows blocos pequenos sem bloquear a placa: os outros programas continuam funcionando. Se o driver não permitir, ele avisa e usa o modo normal.").small().color(INK_MUTED));
                }
                ui.label(
                    RichText::new("Buffer menor dá menos latência e exige mais do processador. Aumente a margem só se ouvir estalos. A maioria dos modelos NAM foi capturada a 48000 Hz.")
                        .small()
                        .color(INK_MUTED),
                );
                let mut lim = self.master.limiter.load(Ordering::Relaxed);
                if ui.checkbox(&mut lim, "Limitador de proteção na saída").changed() {
                    self.master.limiter.store(lim, Ordering::Relaxed);
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = if self.running.is_some() { "Aplicar e reiniciar o áudio" } else { "Aplicar" };
                    if ui.add(egui::Button::new(RichText::new(label).color(BG)).fill(PATINA)).clicked() {
                        apply = true;
                    }
                    if ui.button("Atualizar lista").clicked() {
                        let h = self.pending_cfg.host.clone();
                        self.cfg.host = h;
                        self.refresh_devices();
                    }
                });
                if self.pending_cfg.host != host_before {
                    self.cfg.host = self.pending_cfg.host.clone();
                    self.refresh_devices();
                }
            });
        if apply {
            self.cfg = self.pending_cfg.clone();
            if self.running.is_some() {
                self.start();
            }
            open = false;
        }
        self.show_device = open;
    }
}

#[derive(Clone, Copy)]
enum Act {
    Select,
    Toggle,
}

fn readout(ui: &mut egui::Ui, value: &str, label: &str, col: Color32) -> egui::Response {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(RichText::new(value).font(display(20.0)).color(col));
        ui.label(RichText::new(label).small().color(INK_MUTED));
    })
    .response
}

/// Cor da faixa e nome do tipo de cada bloco.
fn category(kind: &SlotKind) -> (Color32, &'static str) {
    match kind {
        SlotKind::Nativo { efeito } => match efeito {
            BuiltinKind::Gate | BuiltinKind::Compressor => (STEEL, "Dinâmica"),
            BuiltinKind::Drive => (BRASS, "Pedal de ganho"),
            BuiltinKind::Eq | BuiltinKind::Gain => (STEEL, "Tom e volume"),
            BuiltinKind::Pitch => (COPPER, "Muda a afinação"),
            BuiltinKind::MicPre => (STEEL, "Microfone"),
            BuiltinKind::Doubler | BuiltinKind::Harmony | BuiltinKind::SmartHarmony => (PATINA, "Vozes"),
            BuiltinKind::Radio => (BRASS, "Distorção de caráter"),
            BuiltinKind::CabSim => (COPPER, "Caixa por filtros"),
            BuiltinKind::Chorus => (PATINA, "Modulação"),
            BuiltinKind::Delay | BuiltinKind::Reverb => (PATINA, "Ambiência"),
        },
        SlotKind::Nam { .. } => (BRASS, "Amplificador NAM"),
        SlotKind::Ir { .. } => (COPPER, "Caixa por IR"),
        SlotKind::Vst3 { .. } => (INK_MUTED, "Plugin VST3"),
    }
}

fn pedal_name(kind: &SlotKind) -> String {
    let stem = |p: &std::path::Path| p.file_stem().map(|s| s.to_string_lossy().replace(['_', '-'], " ")).unwrap_or_default();
    match kind {
        SlotKind::Nativo { efeito } => efeito.label().into(),
        SlotKind::Nam { arquivo } | SlotKind::Ir { arquivo } | SlotKind::Vst3 { arquivo, .. } => stem(arquivo),
    }
}

/// Terminal de entrada/saída nas pontas da pedaleira, com LED de nível.
/// Entrada da pedaleira: nível + footswitch "Sem efeitos" (som direto da guitarra).
fn input_terminal(ui: &mut egui::Ui, db: f32, master: &Master) -> Rect {
    let direct = master.bypass_all.load(Ordering::Relaxed);
    let (rect, _) = ui.allocate_exact_size(vec2(86.0, 236.0), Sense::hover());
    let p = ui.painter().clone();
    p.rect_filled(rect, 8.0, PANEL);
    let border = if direct { Stroke::new(1.5_f32, BRASS) } else { Stroke::new(1.0_f32, PLATE) };
    p.rect_stroke(rect, 8.0, border, StrokeKind::Inside);
    p.text(pos2(rect.center().x, rect.top() + 18.0), Align2::CENTER_CENTER, "Entrada", FontId::proportional(13.0), INK_MUTED);
    let led = pos2(rect.center().x, rect.top() + 44.0);
    let col = if db > -3.0 { SIGNAL } else if db > -12.0 { BRASS } else { PATINA };
    let a = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
    p.circle_filled(led, 9.0 * a.max(0.01), dim(col, 0.25 * a));
    p.circle_filled(led, 4.0, if a > 0.05 { col } else { dim(col, 0.15) });
    let (txt, tcol) = if direct { ("Som direto", BRASS) } else { ("Com efeitos", INK_MUTED) };
    p.text(pos2(rect.center().x, rect.bottom() - 74.0), Align2::CENTER_CENTER, txt, FontId::proportional(12.5), tcol);
    let sw = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 62.0), rect.right_bottom() - vec2(0.0, 8.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(sw).layout(Layout::top_down(Align::Center)));
    // LED aceso = som direto (efeitos desligados).
    let resp = widgets::footswitch(&mut child, direct, BRASS)
        .on_hover_text("Sem efeitos: ouve o som direto da guitarra, sem nenhum pedal. Ritmo e looper continuam.");
    if resp.clicked() {
        master.bypass_all.store(!direct, Ordering::Relaxed);
    }
    rect
}

fn terminal(ui: &mut egui::Ui, label: &str, db: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(64.0, 120.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8.0, PANEL);
    p.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, PLATE), StrokeKind::Inside);
    p.text(pos2(rect.center().x, rect.top() + 18.0), Align2::CENTER_CENTER, label, FontId::proportional(13.0), INK_MUTED);
    let led = pos2(rect.center().x, rect.bottom() - 22.0);
    let col = if db > -3.0 { SIGNAL } else if db > -12.0 { BRASS } else { PATINA };
    let a = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
    p.circle_filled(led, 9.0 * a.max(0.01), dim(col, 0.25 * a));
    p.circle_filled(led, 4.0, if a > 0.05 { col } else { dim(col, 0.15) });
    rect
}

/// Desenha um pedal na pedaleira. Devolve o retângulo e a ação do usuário.
fn pedal(ui: &mut egui::Ui, i: usize, s: &mut UiSlot, selected: bool) -> (Rect, Option<Act>) {
    let (accent, kind_label) = category(&s.spec.kind);
    let defs = s.spec.kind.defs();
    let knob_ids: Vec<usize> = defs
        .iter()
        .enumerate()
        .filter(|(_, d)| matches!(d.kind, ParamKind::Linear | ParamKind::Log | ParamKind::Steps))
        .map(|(k, _)| k)
        .take(4)
        .collect();
    let big = matches!(s.spec.kind, SlotKind::Nam { .. } | SlotKind::Ir { .. });
    let w = if big { 196.0 } else { 176.0 };
    let (rect, bg) = ui.allocate_exact_size(vec2(w, 300.0), Sense::click());
    let on = !s.shared.bypassed();
    let mut act = None;
    if bg.clicked() {
        act = Some(Act::Select);
    }

    let p = ui.painter().clone();
    // Sombra, chapa e borda iluminada em cima (sugere metal dobrado).
    p.rect_filled(rect.translate(vec2(0.0, 4.0)), 12.0, dim(Color32::BLACK, 0.35));
    p.rect_filled(rect, 12.0, PLATE);
    p.line_segment([rect.left_top() + vec2(12.0, 0.8), rect.right_top() + vec2(-12.0, 0.8)], Stroke::new(1.2_f32, PLATE_HI));
    let stripe = Rect::from_min_size(rect.left_top() + vec2(14.0, 12.0), vec2(w - 28.0, 4.0));
    p.rect_filled(stripe, 2.0, if on { accent } else { dim(accent, 0.3) });
    for c in [rect.left_top() + vec2(8.0, 8.0), rect.right_top() + vec2(-8.0, 8.0), rect.left_bottom() + vec2(8.0, -8.0), rect.right_bottom() + vec2(-8.0, -8.0)] {
        widgets::screw(&p, c);
    }
    let outline = if selected { Stroke::new(2.0_f32, PATINA) } else if bg.hovered() { Stroke::new(1.0_f32, dim(PATINA, 0.5)) } else { Stroke::new(1.0_f32, dim(Color32::BLACK, 0.4)) };
    p.rect_stroke(rect, 12.0, outline, StrokeKind::Outside);

    // Nome e tipo
    let name = pedal_name(&s.spec.kind);
    let name = if name.chars().count() > 18 { format!("{}…", name.chars().take(17).collect::<String>()) } else { name };
    p.text(pos2(rect.center().x, rect.top() + 32.0), Align2::CENTER_CENTER, name, display(17.0), if on { INK } else { INK_MUTED });
    p.text(pos2(rect.center().x, rect.top() + 50.0), Align2::CENTER_CENTER, kind_label, FontId::proportional(11.5), INK_MUTED);

    let inner = Rect::from_min_max(rect.left_top() + vec2(8.0, 62.0), rect.right_bottom() - vec2(8.0, 8.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Center)));
    child.spacing_mut().item_spacing = vec2(2.0, 0.0);
    let warn = s.error.is_some() || s.warning.is_some();
    if knob_ids.is_empty() {
        let msg = match &s.vst {
            Some(v) => format!("{} parâmetros\nabra para editar", v.params.len()),
            None if matches!(s.spec.kind, SlotKind::Vst3 { .. }) => "Carrega ao ligar".to_string(),
            None => String::new(),
        };
        child.add_space(40.0);
        child.label(RichText::new(msg).small().color(INK_MUTED));
        child.add_space(child.available_height() - 54.0);
    } else {
        for row in knob_ids.chunks(2) {
            child.horizontal(|ui| {
                let total = row.len() as f32 * 78.0 + 2.0;
                ui.add_space(((inner.width() - total) / 2.0).max(0.0));
                for &k in row {
                    let d = &defs[k];
                    let mut v = s.shared.p(k);
                    if widgets::knob(ui, egui::Id::new(("pk", i, k)), d, &mut v, 40.0, accent).changed() {
                        s.shared.params[k].set(v);
                    }
                }
            });
        }
        
    }
    // Escolhas (modo, tipo, intervalos) em texto, logo acima do footswitch.
    let choices: Vec<String> = defs
        .iter()
        .enumerate()
        .filter_map(|(k, d)| match d.kind {
            ParamKind::Choice(opts) => {
                let i = (s.shared.p(k).round() as usize).min(opts.len() - 1);
                Some(format!("{}: {}", d.name, opts[i]))
            }
            _ => None,
        })
        .take(if knob_ids.len() <= 2 { 4 } else { 2 })
        .collect();
    for (n, line) in choices.iter().enumerate() {
        let y = rect.bottom() - 70.0 - (choices.len() - 1 - n) as f32 * 15.0;
        p.text(pos2(rect.center().x, y), Align2::CENTER_CENTER, line, FontId::proportional(12.0), if on { INK_MUTED } else { dim(INK_MUTED, 0.5) });
    }
    child.with_layout(Layout::bottom_up(Align::Center), |ui| {
        if widgets::footswitch(ui, on, accent).clicked() {
            act = Some(Act::Toggle);
        }
    });
    if warn {
        let c = rect.right_top() + vec2(-22.0, 32.0);
        p.circle_filled(c, 7.0, if s.error.is_some() { SIGNAL } else { BRASS });
        p.text(c, Align2::CENTER_CENTER, "!", display(13.0), BG);
    }
    (rect, act)
}

/// Notas das 6 cordas (Mi padrão deslocado), ex.: −2 → "D G C F A D".
fn tuning_names(semis: i32) -> String {
    const SHARP: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    const FLAT: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];
    let names = if semis < 0 { FLAT } else { SHARP };
    [4, 9, 2, 7, 11, 4].iter().map(|&n: &i32| names[(n + semis).rem_euclid(12) as usize]).collect::<Vec<_>>().join(" ")
}

fn inspector_params(ui: &mut egui::Ui, i: usize, s: &mut UiSlot, accent: Color32) {
    let defs = s.spec.kind.defs();
    if matches!(s.spec.kind, SlotKind::Nativo { efeito: BuiltinKind::SmartHarmony }) {
        ui.label(RichText::new("Escolha o tom e a escala da música. A harmonia detecta a nota que você toca e escolhe o intervalo dentro da escala: sobre o Mi em Dó maior, a 3ª acima é Sol; sobre o Fá, é Lá.").color(INK));
        ui.label(
            RichText::new("Para sax, use \"Tom escrito para\" e escolha o tom como está na sua partitura. Funciona com uma nota por vez; notas fora da escala recebem harmonia paralela.")
                .small()
                .color(INK_MUTED),
        );
        ui.add_space(6.0);
    }
    if matches!(s.spec.kind, SlotKind::Nativo { efeito: BuiltinKind::Pitch }) {
        let semis = s.shared.p(0).round() as i32;
        let txt = if semis == 0 {
            "Afinação normal (E A D G B E). Gire Semitons para baixar ou subir.".to_string()
        } else {
            format!("Com a guitarra em afinação padrão, ela vai soar como {}.", tuning_names(semis))
        };
        ui.label(RichText::new(txt).color(INK));
        ui.label(
            RichText::new("Deixe este pedal antes do amp: com sinal limpo o resultado é melhor. Acordes muito cheios podem soar com leve ondulação.")
                .small()
                .color(INK_MUTED),
        );
        ui.add_space(6.0);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(18.0, 12.0);
        for (k, d) in defs.iter().enumerate() {
            if matches!(d.kind, ParamKind::Linear | ParamKind::Log | ParamKind::Steps) {
                let mut v = s.shared.p(k);
                if widgets::knob(ui, egui::Id::new(("ik", i, k)), d, &mut v, 58.0, accent).changed() {
                    s.shared.params[k].set(v);
                }
            }
        }
    });
    // Escolhas e chaves lado a lado (quebram linha quando falta espaço).
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(16.0, 10.0);
        for (k, d) in defs.iter().enumerate() {
            match d.kind {
                ParamKind::Toggle => {
                    ui.horizontal(|ui| {
                        let mut b = s.shared.p(k) > 0.5;
                        if widgets::toggle(ui, &mut b, d.name, accent).changed() {
                            s.shared.params[k].set(if b { 1.0 } else { 0.0 });
                        }
                    });
                }
                ParamKind::Choice(opts) => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(d.name).color(INK_MUTED));
                        let mut idx = (s.shared.p(k).round() as usize).min(opts.len() - 1);
                        // Poucas opções: botões lado a lado. Muitas (ex.: 12 tons): lista suspensa.
                        let changed = if opts.len() <= 6 {
                            widgets::segmented(ui, opts, &mut idx, accent)
                        } else {
                            let mut c = false;
                            egui::ComboBox::from_id_salt(("insp_choice", i, k)).width(130.0).selected_text(opts[idx]).show_ui(ui, |ui| {
                                for (j, o) in opts.iter().enumerate() {
                                    c |= ui.selectable_value(&mut idx, j, *o).changed();
                                }
                            });
                            c
                        };
                        if changed {
                            s.shared.params[k].set(idx as f32);
                        }
                    });
                }
                _ => {}
            }
        }
    });

    if let Some(vst) = s.vst.as_mut() {
        let SlotKind::Vst3 { parametros, .. } = &mut s.spec.kind else { return };
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Parâmetros do plugin ({})", vst.params.len())).color(INK_MUTED));
        egui::Grid::new(("vstgrid", i)).num_columns(2).spacing([16.0, 6.0]).striped(false).show(ui, |ui| {
            for p in vst.params.iter_mut() {
                ui.label(format!("{} {}", p.name, p.unit).trim().to_string());
                let mut v = p.value as f32;
                let mut sl = egui::Slider::new(&mut v, 0.0..=1.0).show_value(true);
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
                ui.end_row();
            }
        });
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn short(s: &str) -> String {
    if s.chars().count() > 40 {
        format!("{}…", s.chars().take(39).collect::<String>())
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
        egui::Panel::top("top")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(18, 10)))
            .show_inside(ui, |ui| self.ui_top(ui));
        egui::Panel::bottom("bottom")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(18, 6)))
            .show_inside(ui, |ui| self.ui_bottom(ui));
        egui::Panel::bottom("rhythm")
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(18, 8)).stroke(Stroke::new(1.0_f32, PLATE)))
            .show_inside(ui, |ui| self.ui_rhythm(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::symmetric(18, 16)))
            .show_inside(ui, |ui| {
                if self.show_tuner {
                    self.ui_tuner(ui);
                }
                self.ui_board(ui);
                self.ui_inspector(ui);
            });
        let ctx = ui.ctx().clone();
        self.ui_device_window(&ctx);
        self.ui_editor(&ctx);
        self.ui_diag_window(&ctx);
        // Espaço aciona o botão principal do looper (fora de campos de texto).
        if self.running.is_some() && !ctx.egui_wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            self.looper_cmd(crate::rhythm::CMD_MAIN);
        }
        ctx.request_repaint_after(Duration::from_millis(33));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop();
    }
}
