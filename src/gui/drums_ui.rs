//! Aba Bateria: pads do kit (MIDI), editor de cada peça, entrada MIDI e
//! mixer da bateria microfonada.

use super::App;
use crate::drumkit::{default_pieces, note_map, DrumMode, KitCmd, MicSpec, PieceSource, SourceRt, MAX_MICS, NUM_PIECES, PIECES};
use crate::drums::KITS;
use crate::i18n::{tr, tr_drum, trf};
use crate::params::{gain_to_db, ParamDef, ParamKind};
use crate::rhythm::INST_NAMES;
use crate::theme::*;
use crate::widgets;
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

const VOL: ParamDef = ParamDef::lin("Volume", -30.0, 12.0, 0.0, "dB");
const TUNE: ParamDef = ParamDef::lin("Afinação", -12.0, 12.0, 0.0, "st");
const PAN: ParamDef = ParamDef::lin("Pan", -100.0, 100.0, 0.0, "%");
const MIC_GAIN: ParamDef = ParamDef::lin("Ganho", -24.0, 24.0, 0.0, "dB");

/// Lê um .wav do usuário como mono (fica na memória enquanto o app estiver aberto).
pub(crate) fn load_sample(path: &Path) -> anyhow::Result<(&'static [f32], f32)> {
    let (chans, sr) = crate::chain::read_wav(path)?;
    let n = chans.first().map(|c| c.len()).unwrap_or(0);
    if n < 2 {
        anyhow::bail!("arquivo vazio: {}", path.display());
    }
    let k = chans.len() as f32;
    let mono: Vec<f32> = (0..n).map(|i| chans.iter().map(|c| c[i]).sum::<f32>() / k).collect();
    Ok((Box::leak(mono.into_boxed_slice()), sr as f32))
}

impl App {
    /// Liga o modo certo na thread de áudio e manda sons, mapa e níveis do kit.
    pub(crate) fn sync_drums(&mut self) {
        let shared = self.master.drums.clone();
        let on = self.instrument == crate::chain::Instrument::Bateria;
        let mode = match (on, self.drum.modo) {
            (false, _) => 0,
            (true, DrumMode::Midi) => 1,
            (true, DrumMode::Microfonada) => 2,
        };
        shared.mode.store(mode, Ordering::Relaxed);
        shared.apply_pieces(&self.drum);
        let mut cmds = Vec::new();
        let pieces = self.drum.pecas.clone();
        for (i, p) in pieces.iter().enumerate().take(NUM_PIECES) {
            let src = match &p.fonte {
                PieceSource::Kit { kit, som } => {
                    let k = KITS.iter().position(|x| x == kit).unwrap_or(0);
                    let s = INST_NAMES.iter().position(|x| x == som).unwrap_or(PIECES[i].inst);
                    SourceRt::Kit { kit: k as u8, inst: s as u8 }
                }
                PieceSource::Arquivo { arquivo } => match self.sample_for(arquivo) {
                    Some((data, sr)) => SourceRt::Data { data, sr },
                    None => SourceRt::Off,
                },
                PieceSource::Nenhum => SourceRt::Off,
            };
            cmds.push(KitCmd::Source(i as u8, src));
        }
        cmds.push(KitCmd::Map(note_map(&self.drum)));
        if let Some(r) = self.running.as_mut() {
            for c in cmds {
                let _ = r.kit_cmds.push(c);
            }
        }
    }

    fn sample_for(&mut self, path: &PathBuf) -> Option<(&'static [f32], f32)> {
        if let Some(v) = self.samples.get(path) {
            return Some(*v);
        }
        match load_sample(path) {
            Ok(v) => {
                self.samples.insert(path.clone(), v);
                Some(v)
            }
            Err(e) => {
                self.fail(trf("Não consegui ler a amostra: {}", &[&format!("{e:#}")]));
                None
            }
        }
    }

    /// Canais que a placa precisa capturar: o do instrumento ou, na bateria
    /// microfonada, um para cada microfone.
    pub(crate) fn wanted_capture(&self, preset_channel: Option<usize>) -> (usize, Vec<usize>) {
        if self.instrument == crate::chain::Instrument::Bateria && self.drum.modo == DrumMode::Microfonada && !self.drum.microfones.is_empty() {
            let ch: Vec<usize> = self.drum.microfones.iter().take(MAX_MICS).map(|m| m.canal).collect();
            (ch[0], ch[1..].to_vec())
        } else {
            (preset_channel.unwrap_or(self.cfg.input_channel), Vec::new())
        }
    }

    /// Aplica os canais pedidos; reinicia o áudio se mudaram.
    pub(crate) fn apply_capture(&mut self) {
        let (main, extra) = self.wanted_capture(None);
        if main != self.cfg.input_channel || extra != self.cfg.extra_channels {
            self.cfg.input_channel = main;
            self.cfg.extra_channels = extra;
            if self.running.is_some() {
                self.start();
            }
        }
        self.sync_drums();
    }

    pub(crate) fn ui_drums(&mut self, ui: &mut egui::Ui) {
        let shared = self.master.drums.clone();
        // Barra da aba: modo, MIDI e o que mostrar embaixo.
        ui.horizontal(|ui| {
            let mut m = if self.drum.modo == DrumMode::Midi { 0 } else { 1 };
            if widgets::segmented(ui, &["Bateria eletrônica / MIDI", "Bateria microfonada"], &mut m, PATINA()) {
                self.drum.modo = if m == 0 { DrumMode::Midi } else { DrumMode::Microfonada };
                self.apply_capture();
            }
            ui.add_space(12.0);
            let mut v = self.drum_view as usize;
            let first = if self.drum.modo == DrumMode::Midi { "Peças" } else { "Microfones" };
            if widgets::segmented(ui, &[first, "Efeitos da mixagem"], &mut v, STEEL()) {
                self.drum_view = v as u8;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.drum.modo == DrumMode::Midi {
                    self.ui_midi_port(ui);
                }
            });
        });
        ui.add_space(8.0);
        if self.drum_view == 1 {
            self.ui_board(ui);
            self.ui_inspector(ui);
            return;
        }
        egui::ScrollArea::vertical().id_salt("drums_view").auto_shrink([false, false]).show(ui, |ui| match self.drum.modo {
            DrumMode::Midi => self.ui_pads(ui, &shared),
            DrumMode::Microfonada => self.ui_mics(ui, &shared),
        });
    }

    fn ui_midi_port(&mut self, ui: &mut egui::Ui) {
        let shared = &self.master.drums;
        // LED de atividade MIDI.
        let ev = shared.midi_events.load(Ordering::Relaxed);
        if ev != self.midi_seen {
            self.midi_seen = ev;
            self.midi_flash = 1.0;
        }
        self.midi_flash = (self.midi_flash - 0.08).max(0.0);
        let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        ui.painter().circle_filled(r.center(), 5.0, if self.midi_flash > 0.0 { dim(PATINA(), 0.3 + 0.7 * self.midi_flash) } else { dim(PATINA(), 0.15) });
        let current = self.midi_conn.as_ref().map(|c| c.name.clone());
        let label = current.clone().unwrap_or_else(|| tr("Nenhuma entrada MIDI").to_string());
        let mut pick: Option<Option<String>> = None;
        egui::ComboBox::from_id_salt("midi_port").width(240.0).selected_text(super::short(&label, 34)).show_ui(ui, |ui| {
            if ui.selectable_label(current.is_none(), tr("Nenhuma")).clicked() {
                pick = Some(None);
            }
            for p in &self.midi_ports {
                if ui.selectable_label(current.as_deref() == Some(p.as_str()), p).clicked() {
                    pick = Some(Some(p.clone()));
                }
            }
        });
        if ui.small_button(tr("Atualizar")).on_hover_text(tr("Procura de novo as entradas MIDI (ligou um aparelho agora?)")).clicked() {
            self.midi_ports = crate::midi::ports();
        }
        widgets::caption(ui, "Entrada MIDI");
        if let Some(p) = pick {
            self.settings.midi_port = p.clone();
            self.connect_midi(p);
        }
    }

    pub(crate) fn connect_midi(&mut self, port: Option<String>) {
        self.midi_conn = None;
        if let Some(name) = port {
            match crate::midi::connect(&name, self.master.drums.clone()) {
                Ok(c) => {
                    self.notify(trf("MIDI conectado: {}", &[&name]), None);
                    self.midi_conn = Some(c);
                }
                Err(e) => self.fail(format!("{e:#}")),
            }
        }
    }

    fn ui_pads(&mut self, ui: &mut egui::Ui, shared: &crate::drumkit::DrumShared) {
        // "Aprender": a próxima nota recebida passa a tocar a peça escolhida.
        if let Some(p) = self.learn {
            let seq = shared.note_seq.load(Ordering::Relaxed);
            if seq != self.learn_seq {
                let note = shared.last_note.load(Ordering::Relaxed) as u8;
                for piece in self.drum.pecas.iter_mut() {
                    piece.notas.retain(|n| *n != note);
                }
                self.drum.pecas[p].notas.push(note);
                self.learn = None;
                self.notify(trf("{} agora toca com a nota {}.", &[&tr_drum(PIECES[p].name), &crate::midi::note_label(note)]), None);
                self.sync_drums();
            }
        }
        let audio = self.running.is_some();
        // Grade de pads: 7 por linha.
        let w = ui.available_width();
        let gap = 10.0;
        let pad_w = ((w - 6.0 * gap) / 7.0).min(210.0);
        let pad_h = 78.0;
        let mut clicked: Option<(usize, u8)> = None;
        for row in 0..2 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for col in 0..7 {
                    let i = row * 7 + col;
                    let (rect, resp) = ui.allocate_exact_size(vec2(pad_w, pad_h), Sense::click());
                    let hits = shared.pieces[i].hits.load(Ordering::Relaxed);
                    if hits != self.hit_seen[i] {
                        self.hit_seen[i] = hits;
                        self.flash[i] = 1.0;
                    }
                    self.flash[i] = (self.flash[i] - 0.06).max(0.0);
                    let sel = self.drum_sel == i;
                    let p = ui.painter();
                    let base = if sel { PLATE_HI() } else { PLATE() };
                    p.rect_filled(rect, 10.0, base);
                    if self.flash[i] > 0.0 {
                        p.rect_filled(rect, 10.0, dim(BRASS(), 0.55 * self.flash[i]));
                    }
                    let stroke = if self.learn == Some(i) { Stroke::new(2.0_f32, SIGNAL()) } else if sel { Stroke::new(2.0_f32, PATINA()) } else { Stroke::new(1.0_f32, dim(Color32::BLACK, 0.4)) };
                    p.rect_stroke(rect, 10.0, stroke, StrokeKind::Inside);
                    let spec = &self.drum.pecas[i];
                    p.text(rect.center_top() + vec2(0.0, 20.0), Align2::CENTER_CENTER, tr_drum(PIECES[i].name), display(16.0), INK());
                    let src = match &spec.fonte {
                        PieceSource::Kit { kit, som } => format!("{} · {}", tr(kit), tr_drum(som)),
                        PieceSource::Arquivo { arquivo } => arquivo.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                        PieceSource::Nenhum => tr("sem som").to_string(),
                    };
                    p.text(rect.center_top() + vec2(0.0, 40.0), Align2::CENTER_CENTER, super::short(&src, 24), FontId::proportional(11.5), INK_MUTED());
                    let notes = if self.learn == Some(i) {
                        tr("toque o pad…").to_string()
                    } else if spec.notas.is_empty() {
                        tr("sem nota MIDI").to_string()
                    } else {
                        spec.notas.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" · ")
                    };
                    p.text(rect.center_bottom() - vec2(0.0, 14.0), Align2::CENTER_CENTER, notes, FontId::proportional(11.5), if self.learn == Some(i) { SIGNAL() } else { dim(INK_MUTED(), 0.8) });
                    let resp = resp.on_hover_text(tr("Clique para tocar e editar · Shift+clique toca fraco"));
                    if resp.clicked() {
                        let soft = ui.input(|x| x.modifiers.shift);
                        clicked = Some((i, if soft { 45 } else { 105 }));
                    }
                }
            });
            ui.add_space(gap);
        }
        if let Some((i, vel)) = clicked {
            self.drum_sel = i;
            if let Some(r) = self.running.as_mut() {
                let _ = r.kit_cmds.push(KitCmd::Hit(i as u8, vel));
            }
        }
        if !audio {
            ui.label(RichText::new(tr("Ligue o áudio para ouvir o kit.")).color(INK_MUTED()));
        }
        ui.add_space(4.0);
        ui.horizontal_top(|ui| {
            let info_w = 330.0;
            let left = (ui.available_width() - info_w - 24.0).max(400.0);
            ui.allocate_ui_with_layout(vec2(left, ui.available_height()), Layout::top_down(Align::Min), |ui| {
                ui.set_width(left);
                self.ui_piece_editor(ui);
            });
            ui.add_space(20.0);
            ui.allocate_ui_with_layout(vec2(info_w, ui.available_height()), Layout::top_down(Align::Min), |ui| {
                ui.set_width(info_w);
                self.ui_kit_options(ui);
            });
        });
    }

    fn ui_piece_editor(&mut self, ui: &mut egui::Ui) {
        let i = self.drum_sel.min(NUM_PIECES - 1);
        let mut changed = false;
        let mut resync = false;
        let ir_dir = self.settings.folders.ir.clone();
        let mut file_req = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr_drum(PIECES[i].name)).font(display(22.0)));
            ui.add_space(10.0);
            let spec = &mut self.drum.pecas[i];
            // Som: kit + instrumento, arquivo próprio ou nenhum.
            let (mut kit, mut som) = match &spec.fonte {
                PieceSource::Kit { kit, som } => (kit.clone(), som.clone()),
                _ => (String::new(), INST_NAMES[PIECES[i].inst].to_string()),
            };
            let kit_label = match &spec.fonte {
                PieceSource::Kit { .. } => tr(&kit).to_string(),
                PieceSource::Arquivo { .. } => tr("Arquivo próprio").to_string(),
                PieceSource::Nenhum => tr("Sem som").to_string(),
            };
            let mut new_src: Option<PieceSource> = None;
            egui::ComboBox::from_id_salt("piece_kit").width(140.0).selected_text(kit_label).show_ui(ui, |ui| {
                for k in KITS {
                    if ui.selectable_label(kit == k, tr(k)).clicked() {
                        kit = k.to_string();
                        new_src = Some(PieceSource::Kit { kit: kit.clone(), som: som.clone() });
                    }
                }
                ui.separator();
                if ui.selectable_label(matches!(spec.fonte, PieceSource::Arquivo { .. }), tr("Arquivo próprio (.wav)…")).clicked() {
                    file_req = Some(crate::files::Request::open(crate::files::Purpose::DrumSample(i), tr("Amostra"), &["wav"], ir_dir.clone()));
                }
                if ui.selectable_label(matches!(spec.fonte, PieceSource::Nenhum), tr("Sem som")).clicked() {
                    new_src = Some(PieceSource::Nenhum);
                }
            });
            if let PieceSource::Kit { .. } = &spec.fonte {
                egui::ComboBox::from_id_salt("piece_som").width(150.0).selected_text(tr_drum(&som)).show_ui(ui, |ui| {
                    for s in INST_NAMES {
                        if ui.selectable_label(som == s, tr_drum(s)).clicked() {
                            som = s.to_string();
                            new_src = Some(PieceSource::Kit { kit: kit.clone(), som: som.clone() });
                        }
                    }
                });
            }
            if let PieceSource::Arquivo { arquivo } = &spec.fonte {
                ui.label(RichText::new(super::short(&arquivo.display().to_string(), 40)).small().color(INK_MUTED())).on_hover_text(arquivo.display().to_string());
            }
            if let Some(s) = new_src {
                spec.fonte = s;
                resync = true;
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            let spec = &mut self.drum.pecas[i];
            let mut v = spec.volume_db;
            if widgets::knob(ui, egui::Id::new(("pv", i)), &VOL, &mut v, 52.0, PATINA()).changed() {
                spec.volume_db = v;
                changed = true;
            }
            let mut t = spec.afinacao;
            if widgets::knob(ui, egui::Id::new(("pt", i)), &TUNE, &mut t, 52.0, COPPER()).changed() {
                spec.afinacao = (t * 10.0).round() / 10.0;
                changed = true;
            }
            let mut p = spec.pan * 100.0;
            if widgets::knob(ui, egui::Id::new(("pp", i)), &PAN, &mut p, 52.0, STEEL()).changed() {
                spec.pan = p / 100.0;
                changed = true;
            }
            ui.vertical(|ui| {
                widgets::caption(ui, "Notas MIDI");
                ui.horizontal_wrapped(|ui| {
                    let mut remove = None;
                    let spec = &mut self.drum.pecas[i];
                    for (k, n) in spec.notas.iter().enumerate() {
                        if ui.small_button(format!("{}  ×", crate::midi::note_label(*n))).on_hover_text(tr("Clique para tirar esta nota")).clicked() {
                            remove = Some(k);
                        }
                    }
                    if let Some(k) = remove {
                        spec.notas.remove(k);
                        resync = true;
                    }
                });
                ui.horizontal(|ui| {
                    let learning = self.learn == Some(i);
                    let label = if learning { tr("Cancelar") } else { tr("Aprender nota") };
                    if ui.add_enabled(self.running.is_some(), egui::Button::new(label)).on_hover_text(tr("Clique e toque o pad da bateria: a nota passa a tocar esta peça")).on_disabled_hover_text(tr("Ligue o áudio primeiro")).clicked() {
                        if learning {
                            self.learn = None;
                        } else {
                            self.learn = Some(i);
                            self.learn_seq = self.master.drums.note_seq.load(Ordering::Relaxed);
                        }
                    }
                    let mut add: i32 = -1;
                    egui::ComboBox::from_id_salt("add_note").width(110.0).selected_text(tr("Adicionar…")).show_ui(ui, |ui| {
                        for n in 22u8..=81 {
                            if ui.selectable_label(false, crate::midi::note_label(n)).clicked() {
                                add = n as i32;
                            }
                        }
                    });
                    if add >= 0 {
                        let n = add as u8;
                        for piece in self.drum.pecas.iter_mut() {
                            piece.notas.retain(|x| *x != n);
                        }
                        self.drum.pecas[i].notas.push(n);
                        resync = true;
                    }
                });
            });
        });
        if changed {
            self.master.drums.apply_pieces(&self.drum);
        }
        if file_req.is_some() {
            self.file_req = file_req;
        }
        if resync {
            self.sync_drums();
        }
    }

    /// Amostra .wav própria escolhida para uma peça.
    pub(crate) fn set_piece_file(&mut self, i: usize, p: std::path::PathBuf) {
        if let Some(spec) = self.drum.pecas.get_mut(i) {
            spec.fonte = PieceSource::Arquivo { arquivo: p };
            self.sync_drums();
        }
    }

    fn ui_kit_options(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("Kit inteiro")).font(display(16.0)).color(PATINA()));
        ui.horizontal(|ui| {
            let mut pick: Option<usize> = None;
            egui::ComboBox::from_id_salt("whole_kit").width(150.0).selected_text(tr("Usar o kit…")).show_ui(ui, |ui| {
                for (k, name) in KITS.iter().enumerate() {
                    if ui.selectable_label(false, tr(name)).clicked() {
                        pick = Some(k);
                    }
                }
            });
            if let Some(k) = pick {
                // Troca os sons de todas as peças que vêm de um kit; mantém notas e ajustes.
                let fresh = default_pieces(k);
                for (p, f) in self.drum.pecas.iter_mut().zip(fresh) {
                    if let (PieceSource::Kit { .. }, PieceSource::Kit { kit, som }) = (&p.fonte, f.fonte) {
                        let keep = if let PieceSource::Kit { som: s, .. } = &p.fonte { s.clone() } else { som };
                        p.fonte = PieceSource::Kit { kit, som: keep };
                    }
                }
                self.sync_drums();
            }
        });
        ui.horizontal(|ui| {
            if ui.button(tr("Restaurar mapa General MIDI")).on_hover_text(tr("Volta as notas de todas as peças ao padrão das baterias eletrônicas")).clicked() {
                for (p, def) in self.drum.pecas.iter_mut().zip(PIECES.iter()) {
                    p.notas = def.notes.to_vec();
                }
                self.sync_drums();
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            widgets::caption(ui, "Resposta à força");
            let opts = [(0.6f32, "Leve"), (1.0, "Normal"), (1.6, "Firme")];
            let mut idx = opts.iter().enumerate().min_by(|a, b| (a.1 .0 - self.drum.curva).abs().total_cmp(&(b.1 .0 - self.drum.curva).abs())).map(|x| x.0).unwrap_or(1);
            let labels: Vec<&str> = opts.iter().map(|o| o.1).collect();
            if widgets::segmented(ui, &labels, &mut idx, PATINA()) {
                self.drum.curva = opts[idx].0;
                self.master.drums.apply_pieces(&self.drum);
            }
        });
        ui.label(RichText::new(tr("Leve: toques suaves já soam forte. Firme: é preciso bater mais para chegar ao volume máximo.")).small().color(INK_MUTED()));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if widgets::toggle(ui, &mut self.drum.pedal_invertido, "Pedal do chimbal invertido", PATINA()).changed() {
                self.master.drums.apply_pieces(&self.drum);
            }
        });
        let pedal = self.master.drums.pedal.load(Ordering::Relaxed);
        ui.label(RichText::new(trf("Pedal do chimbal (CC4): {}", &[&pedal])).small().color(INK_MUTED()));
        ui.add_space(6.0);
        ui.label(RichText::new(tr("Baterias eletrônicas usam o mapa General MIDI: as notas já vêm certas. Se uma peça tocar o som errado, use Aprender nota.")).small().color(INK_MUTED()));
    }

    fn ui_mics(&mut self, ui: &mut egui::Ui, shared: &crate::drumkit::DrumShared) {
        let in_ch = self.devices.as_ref().and_then(|d| d.inputs.iter().find(|(n, _)| *n == self.cfg.input).map(|(_, c)| *c as usize)).unwrap_or(2).max(1);
        let n = self.drum.microfones.len().min(MAX_MICS);
        let mut remove: Option<usize> = None;
        let mut channels_changed = false;
        let strip_w = 142.0;
        egui::ScrollArea::horizontal().id_salt("mics").show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for i in 0..n {
                    let sel = self.mic_sel == i;
                    let frame = egui::Frame::new().fill(if sel { PLATE_HI() } else { PLATE() }).corner_radius(10).inner_margin(8).stroke(Stroke::new(if sel { 2.0_f32 } else { 1.0 }, if sel { PATINA() } else { dim(Color32::BLACK, 0.4) }));
                    let r = frame.show(ui, |ui| {
                        ui.set_width(strip_w);
                        ui.vertical_centered(|ui| {
                            let spec = &mut self.drum.microfones[i];
                            ui.add(egui::TextEdit::singleline(&mut spec.nome).desired_width(strip_w - 8.0).horizontal_align(Align::Center));
                            let mut ch = spec.canal;
                            egui::ComboBox::from_id_salt(("mic_ch", i)).width(strip_w - 10.0).selected_text(trf("Entrada {}", &[&(ch + 1)])).show_ui(ui, |ui| {
                                for c in 0..in_ch.max(spec.canal + 1) {
                                    ui.selectable_value(&mut ch, c, trf("Entrada {}", &[&(c + 1)]));
                                }
                            });
                            if ch != spec.canal {
                                spec.canal = ch;
                                channels_changed = true;
                            }
                            let m = &shared.mics[i];
                            ui.horizontal(|ui| {
                                for (k, label) in ["G", "EQ", "C"].into_iter().enumerate() {
                                    let on = !m.fx[k].bypassed();
                                    let b = egui::Button::new(RichText::new(label).small().color(if on { BG() } else { INK_MUTED() })).fill(if on { PATINA() } else { WELL() }).min_size(vec2(28.0, 20.0));
                                    let tip = [tr("Gate (corta o vazamento entre as notas)"), tr("Equalizador"), tr("Compressor")][k];
                                    if ui.add(b).on_hover_text(tip).clicked() {
                                        m.fx[k].bypass.store(on, Ordering::Relaxed);
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.add_space((strip_w - 140.0) / 2.0);
                                let mut g = m.gain_db.get();
                                if widgets::knob_compact(ui, &MIC_GAIN, &mut g, 30.0, PATINA()).changed() {
                                    m.gain_db.set(g);
                                }
                                let mut p = m.pan.get() * 100.0;
                                if widgets::knob_compact(ui, &PAN, &mut p, 30.0, STEEL()).changed() {
                                    m.pan.set(p / 100.0);
                                }
                            });
                            // Medidor do canal (depois da cadeia).
                            let pk = m.peak.get();
                            m.peak.set(0.0);
                            let db = gain_to_db(pk);
                            self.mic_meter[i] = if db > self.mic_meter[i] { db } else { (self.mic_meter[i] - 1.5).max(db) };
                            widgets::led_meter(ui, self.mic_meter[i], strip_w - 12.0);
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let mut mute = m.mute.load(Ordering::Relaxed);
                                let mut solo = m.solo.load(Ordering::Relaxed);
                                if ui.add(egui::Button::new(RichText::new("M").color(if mute { BG() } else { INK() })).fill(if mute { SIGNAL() } else { WELL() }).min_size(vec2(40.0, 22.0))).on_hover_text(tr("Mudo")).clicked() {
                                    mute = !mute;
                                    m.mute.store(mute, Ordering::Relaxed);
                                }
                                if ui.add(egui::Button::new(RichText::new("S").color(if solo { BG() } else { INK() })).fill(if solo { BRASS() } else { WELL() }).min_size(vec2(40.0, 22.0))).on_hover_text(tr("Solo: ouvir só este microfone")).clicked() {
                                    solo = !solo;
                                    m.solo.store(solo, Ordering::Relaxed);
                                }
                            });
                            if n > 1 && ui.small_button(tr("Remover")).on_hover_text(tr("Tira este microfone da mesa")).clicked() {
                                remove = Some(i);
                            }
                        });
                    });
                    if r.response.interact(Sense::click()).clicked() {
                        self.mic_sel = i;
                    }
                }
                if n < MAX_MICS {
                    let b = egui::Button::new(RichText::new(tr("+\nMicrofone")).color(INK_MUTED())).fill(Color32::TRANSPARENT).stroke(Stroke::new(1.5_f32, PLATE_HI())).min_size(vec2(90.0, 120.0)).corner_radius(10);
                    if ui.add(b).clicked() {
                        let next = self.drum.microfones.iter().map(|m| m.canal + 1).max().unwrap_or(0);
                        let mut m: MicSpec = crate::drumkit::default_mics().pop().unwrap();
                        m.nome = trf("Microfone {}", &[&(n + 1)]);
                        m.canal = next;
                        m.pan = 0.0;
                        self.drum.microfones.push(m);
                        // O novo microfone começa com os valores do preset.
                        self.master.drums.capture_mics(&mut self.drum);
                        self.master.drums.apply_levels(&self.drum);
                        channels_changed = true;
                    }
                }
            });
        });
        if let Some(i) = remove {
            self.master.drums.capture_mics(&mut self.drum);
            self.drum.microfones.remove(i);
            self.master.drums.apply_levels(&self.drum);
            self.mic_sel = self.mic_sel.min(self.drum.microfones.len().saturating_sub(1));
            channels_changed = true;
        }
        if channels_changed {
            self.master.drums.capture_mics(&mut self.drum);
            self.master.drums.mic_count.store(self.drum.microfones.len().min(MAX_MICS) as u32, Ordering::Relaxed);
            self.apply_capture();
        }
        let max_ch = self.drum.microfones.iter().map(|m| m.canal + 1).max().unwrap_or(1);
        if max_ch > in_ch && self.devices.is_some() {
            ui.label(RichText::new(trf("A entrada escolhida tem {} canais: microfones em entradas acima disso ficam em silêncio.", &[&in_ch])).small().color(BRASS()));
        }
        ui.add_space(8.0);
        // Detalhes do microfone selecionado: gate, equalizador e compressor.
        let i = self.mic_sel.min(self.drum.microfones.len().saturating_sub(1));
        if self.drum.microfones.is_empty() {
            return;
        }
        let name = self.drum.microfones[i].nome.clone();
        ui.label(RichText::new(name).font(display(19.0)));
        ui.horizontal_top(|ui| {
            for (k, title, kind) in [(0usize, "Gate", crate::dsp::effects::BuiltinKind::Gate), (1, "Equalizador", crate::dsp::effects::BuiltinKind::Eq), (2, "Compressor", crate::dsp::effects::BuiltinKind::Compressor)] {
                let sh = shared.mics[i].fx[k].clone();
                egui::Frame::new().fill(PANEL()).corner_radius(8).inner_margin(8).show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            let mut on = !sh.bypassed();
                            if widgets::toggle(ui, &mut on, title, PATINA()).changed() {
                                sh.bypass.store(!on, Ordering::Relaxed);
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.set_max_width([170.0, 560.0, 480.0][k]);
                            for (pi, d) in kind.defs().iter().enumerate() {
                                if matches!(d.kind, ParamKind::Linear | ParamKind::Log) {
                                    let mut v = sh.p(pi);
                                    if widgets::knob(ui, egui::Id::new(("mfx", i, k, pi)), d, &mut v, 34.0, PATINA()).changed() {
                                        sh.params[pi].set(v);
                                    }
                                }
                            }
                        });
                    });
                });
            }
        });
        if self.running.is_none() {
            ui.label(RichText::new(tr("Ligue o áudio para ouvir os microfones.")).color(INK_MUTED()));
        }
        let _ = (pos2(0.0, 0.0), Rect::NOTHING);
    }
}
