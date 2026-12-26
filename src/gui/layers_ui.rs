//! "Tocar junto": mais de um instrumento ao mesmo tempo, cada um no seu
//! dispositivo. O principal usa a entrada das Configurações; os extras abrem a
//! própria entrada e se somam a ele.
//!
//! A aba à vista pode ser a do principal ou a de um extra. As pedaleiras que
//! estão tocando mas não estão à vista ficam em `parked`.

use super::{board, App, UiSlot};
use crate::chain::{build_slot, Instrument, Preset};
use crate::engine::{Cmd, Slot};
use crate::i18n::{tr, trf};
use crate::layers::{self, Layer, LayerCtl};
use crate::params::{gain_to_db, AtomicF32};
use crate::settings::LayerCfg;
use crate::theme::*;
use crate::widgets;
use eframe::egui::{self, RichText};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// Podem tocar junto do principal. A bateria só toca como principal.
const EXTRAS: [Instrument; 4] = [Instrument::Guitarra, Instrument::Baixo, Instrument::Voz, Instrument::Sax];

/// Uma pedaleira que está tocando (ou vai tocar) sem estar à vista.
pub(crate) struct Board {
    pub slots: Vec<UiSlot>,
    pub preset: Preset,
    pub path: Option<PathBuf>,
    pub clean: Option<Preset>,
    pub transpose: i32,
}

#[derive(Default)]
pub(crate) struct LayerUi {
    pub ctl: Arc<LayerCtl>,
    stream: Option<cpal::Stream>,
    error: Option<String>,
    meter: f32,
}

#[derive(Default)]
pub(crate) struct LayersState {
    pub show: bool,
    pub parked: HashMap<Instrument, Board>,
    pub live: HashMap<Instrument, LayerUi>,
    inputs: Vec<(String, u16)>,
    pub main_meter: f32,
}

pub(crate) fn id_of(i: Instrument) -> u8 {
    1 + Instrument::ALL.iter().position(|x| *x == i).unwrap_or(0) as u8
}

impl App {
    /// Está ligado como extra?
    pub(crate) fn is_layer(&self, i: Instrument) -> bool {
        i != self.main_inst && EXTRAS.contains(&i) && self.settings.layers.get(i.slug()).is_some_and(|c| c.on)
    }

    pub(crate) fn has_layers(&self) -> bool {
        EXTRAS.iter().any(|i| self.is_layer(*i))
    }

    /// Todos os que tocam: o principal e os extras.
    pub(crate) fn sounding(&self) -> Vec<Instrument> {
        std::iter::once(self.main_inst).chain(EXTRAS.into_iter().filter(|i| self.is_layer(*i))).collect()
    }

    pub(crate) fn viewing_main(&self) -> bool {
        self.instrument == self.main_inst
    }

    /// Número da cadeia à vista no motor.
    pub(crate) fn view_target(&self) -> u8 {
        if self.viewing_main() { 0 } else { id_of(self.instrument) }
    }

    /// A cadeia à vista está no motor agora? (um extra sem dispositivo não está)
    pub(crate) fn view_live(&self) -> bool {
        self.running.is_some() && (self.viewing_main() || self.layer_open(self.instrument))
    }

    fn layer_open(&self, i: Instrument) -> bool {
        self.layers.live.get(&i).is_some_and(|y| y.stream.is_some())
    }

    /// Ganho de entrada do instrumento à vista.
    pub(crate) fn view_gain(&self) -> &AtomicF32 {
        match self.layers.live.get(&self.instrument) {
            Some(y) if !self.viewing_main() => &y.ctl.gain_db,
            _ => &self.master.in_gain_db,
        }
    }

    /// Pedais de um instrumento que está tocando.
    pub(crate) fn board_of(&self, i: Instrument) -> Option<&[UiSlot]> {
        if i == self.instrument {
            return Some(&self.slots);
        }
        self.layers.parked.get(&i).map(|b| &b.slots[..])
    }

    fn slots_of(&mut self, i: Instrument) -> &mut Vec<UiSlot> {
        if i == self.instrument {
            return &mut self.slots;
        }
        let b = self.stored_board(i);
        &mut self.layers.parked.entry(i).or_insert(b).slots
    }

    /// Pedaleira guardada (ou a inicial) de um instrumento que não está tocando.
    /// Para quem já está em `parked`, devolve uma vazia que não será usada.
    fn stored_board(&mut self, i: Instrument) -> Board {
        if self.layers.parked.contains_key(&i) {
            return Board { slots: Vec::new(), preset: Preset::default(), path: None, clean: None, transpose: 0 };
        }
        let (p, path) = self.boards.remove(&i).unwrap_or_else(|| (i.default_preset(), None));
        if i != self.main_inst {
            self.layers.live.entry(i).or_default().ctl.gain_db.set(p.ganho_entrada_db);
        }
        let slots: Vec<UiSlot> = p.blocos.iter().cloned().map(UiSlot::idle).collect();
        let mut b = Board { slots, transpose: p.transposicao, preset: p, path, clean: None };
        b.clean = Some(self.snapshot(i, &mut b.slots, &b.preset, b.transpose));
        b
    }

    /// Mostra a aba de um instrumento que já está tocando. O som não muda.
    pub(crate) fn show_board(&mut self, to: Instrument) {
        if to == self.instrument {
            return;
        }
        let next = match self.layers.parked.remove(&to) {
            Some(b) => b,
            None => self.stored_board(to),
        };
        let old = Board {
            slots: std::mem::replace(&mut self.slots, next.slots),
            preset: std::mem::replace(&mut self.preset, next.preset),
            path: std::mem::replace(&mut self.preset_path, next.path),
            clean: std::mem::replace(&mut self.clean, next.clean),
            transpose: std::mem::replace(&mut self.transpose, next.transpose),
        };
        self.layers.parked.insert(self.instrument, old);
        self.instrument = to;
        self.selected = None;
        self.drag_from = None;
        self.meter_in = -90.0;
        self.dirty_checked -= std::time::Duration::from_secs(1);
        self.tuner.reading = None;
    }

    /// Constrói os pedais na taxa do motor. Os que falham ficam na lista com o erro.
    pub(crate) fn build_chain(slots: &mut [UiSlot], sr: f32, problems: &mut Vec<String>) -> Vec<Slot> {
        let mut chain = Vec::new();
        for s in slots.iter_mut() {
            s.sync_spec();
            match build_slot(&s.spec, sr) {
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
                    problems.push(board::pedal_name(&s.spec.kind));
                }
            }
        }
        chain
    }

    pub(crate) fn main_chain(&mut self, sr: f32, problems: &mut Vec<String>) -> Vec<Slot> {
        let main = self.main_inst;
        Self::build_chain(self.slots_of(main), sr, problems)
    }

    /// Garante a pedaleira de cada extra em memória (ao abrir o app).
    pub(crate) fn park_layers(&mut self) {
        for i in EXTRAS {
            if self.is_layer(i) && i != self.instrument {
                self.slots_of(i);
            }
        }
    }

    /// Abre todos os extras ligados (o motor acabou de ligar).
    pub(crate) fn open_layers(&mut self) {
        for i in EXTRAS {
            if self.is_layer(i) {
                self.open_layer(i);
            }
        }
    }

    fn open_layer(&mut self, i: Instrument) {
        let Some(sr) = self.running.as_ref().map(|r| r.sample_rate) else { return };
        let cfg = self.settings.layers.get(i.slug()).cloned().unwrap_or_default();
        let name = tr(i.label());
        let y = self.layers.live.entry(i).or_default();
        let ctl = y.ctl.clone();
        ctl.level_db.set(cfg.level_db);
        ctl.mute.store(cfg.mute, Ordering::Relaxed);
        let Some(dev) = cfg.device else {
            y.error = Some(tr("Escolha o dispositivo.").into());
            return;
        };
        match layers::open_input(&dev, cfg.channel, &ctl) {
            Ok((stream, input)) => {
                y.error = None;
                y.stream = Some(stream);
                let mut problems = Vec::new();
                let chain = Self::build_chain(self.slots_of(i), sr as f32, &mut problems);
                crate::platform::log(&format!("{name} junto: {dev} canal {}, {} Hz", cfg.channel + 1, input.sr));
                self.send(Cmd::AddLayer(Box::new(Layer::new(id_of(i), ctl, input, sr, chain))));
                if !problems.is_empty() {
                    self.fail(trf("Não carregou: {}", &[&problems.join(", ")]));
                }
            }
            Err(e) => {
                let msg = format!("{e:#}");
                y.error = Some(msg.clone());
                self.fail(trf("Não consegui abrir a entrada de {}: {}", &[&name.to_lowercase(), &msg]));
            }
        }
    }

    /// Tira um extra do motor. A pedaleira continua na memória.
    fn close_layer(&mut self, i: Instrument) {
        let Some(y) = self.layers.live.get_mut(&i) else { return };
        y.meter = -90.0;
        if y.stream.take().is_none() {
            return;
        }
        self.send(Cmd::RemoveLayer(id_of(i)));
        let mut old = Vec::new();
        for s in self.slots_of(i).iter_mut() {
            s.sync_spec();
            s.loaded = false;
            old.extend(s.vst.take().map(|v| v.control));
        }
        self.graveyard.extend(old);
    }

    /// Fecha as entradas dos extras (o motor vai parar logo em seguida).
    pub(crate) fn stop_layers(&mut self) {
        for y in self.layers.live.values_mut() {
            y.stream = None;
            y.meter = -90.0;
        }
    }

    pub(crate) fn set_layer(&mut self, i: Instrument, on: bool) {
        if on == self.is_layer(i) || i == self.main_inst {
            return;
        }
        if on {
            if self.layers.inputs.is_empty() {
                self.layers.inputs = layers::list_inputs();
            }
            // Sugere um aparelho que ainda não esteja em uso.
            let mut used: Vec<String> = vec![self.cfg.input.clone()];
            used.extend(EXTRAS.iter().filter(|x| self.is_layer(**x)).filter_map(|x| self.settings.layers.get(x.slug())?.device.clone()));
            let free = self.layers.inputs.iter().map(|(n, _)| n).find(|n| !used.contains(n) && !is_loopback(n)).cloned();
            let c = self.settings.layers.entry(i.slug().into()).or_default();
            c.on = true;
            c.device = c.device.take().or(free);
            self.slots_of(i);
            self.open_layer(i);
        } else {
            self.close_layer(i);
            self.show_board(if self.instrument == i { self.main_inst } else { self.instrument });
            if let Some(mut b) = self.layers.parked.remove(&i) {
                let p = self.snapshot(i, &mut b.slots, &b.preset, b.transpose);
                self.boards.insert(i, (p, b.path));
            }
            if let Some(c) = self.settings.layers.get_mut(i.slug()) {
                c.on = false;
            }
        }
        self.save_session();
    }

    /// Medidores e aparelhos desconectados (a cada quadro).
    pub(crate) fn poll_layers(&mut self) {
        let mut lost = Vec::new();
        for (i, y) in self.layers.live.iter_mut() {
            let p = gain_to_db(y.ctl.peak.get());
            y.ctl.peak.set(0.0);
            y.meter = if p > y.meter { p } else { (y.meter - 1.5).max(p) };
            if y.stream.is_some() && y.ctl.lost.load(Ordering::Relaxed) {
                lost.push(*i);
            }
        }
        for i in lost {
            self.close_layer(i);
            if let Some(y) = self.layers.live.get_mut(&i) {
                y.error = Some(tr("Desconectado.").into());
            }
            self.fail(trf("O dispositivo de {} parou de responder (desconectado?). Os outros continuam tocando.", &[&tr(i.label()).to_lowercase()]));
        }
        self.meter_in = match self.layers.live.get(&self.instrument) {
            Some(y) if !self.viewing_main() => y.meter,
            _ => self.layers.main_meter,
        };
        // O aprendizado do chiado sempre escuta o principal.
        let src = if self.hiss.learning.is_some() { 0 } else { self.view_target() };
        self.master.tuner_src.store(src, Ordering::Relaxed);
    }

    /// Entrada do extra à vista, escolhida na faixa de controle.
    pub(crate) fn ui_layer_pick(&mut self, ui: &mut egui::Ui, w: f32) {
        let i = self.instrument;
        let cur = self.settings.layers.get(i.slug()).cloned().unwrap_or_default();
        let name = cur.device.unwrap_or_default();
        let mut pick = None;
        let opened = super::device_ui::picker(ui, &name, w, tr("Clique para trocar a entrada"), |ui| {
            for (n, _) in &self.layers.inputs {
                if ui.selectable_label(*n == name, n).clicked() && *n != name {
                    pick = Some((n.clone(), 0));
                }
            }
            let n = self.layers.inputs.iter().find(|(n, _)| *n == name).map_or(1, |x| x.1 as usize);
            if let Some(k) = super::device_ui::channels(ui, n, cur.channel) {
                pick = Some((name.clone(), k));
            }
        });
        if opened {
            self.layers.inputs = layers::list_inputs();
        }
        if let Some((n, k)) = pick {
            let c = self.settings.layers.entry(i.slug().into()).or_default();
            c.device = Some(n);
            c.channel = k;
            self.close_layer(i);
            self.open_layer(i);
        }
    }

    pub(crate) fn toggle_layers_panel(&mut self) {
        self.open_panel(super::Panel::Layers);
        if self.layers.show {
            self.layers.inputs = layers::list_inputs();
        }
    }

    pub(crate) fn ui_layers(&mut self, ui: &mut egui::Ui) {
        enum Do {
            Set(Instrument, bool),
            Reopen(Instrument),
            Go(Instrument),
            Refresh,
        }
        let mut act = None;
        egui::Frame::new().fill(PANEL()).corner_radius(10).inner_margin(egui::Margin::symmetric(18, 14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Tocar junto")).font(display(22.0)).color(INK()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Fechar")).clicked() {
                        self.layers.show = false;
                    }
                    if ui.button(tr("Atualizar lista")).clicked() {
                        act = Some(Do::Refresh);
                    }
                });
            });
            ui.label(
                RichText::new(tr("Ligue outros instrumentos ao mesmo tempo, cada um no seu dispositivo e com a sua pedaleira. A saída, a gravação e a transmissão recebem a soma de todos."))
                    .color(INK_MUTED()),
            );
            ui.add_space(8.0);
            let main = self.main_inst;
            egui::Grid::new("layers").num_columns(6).spacing([14.0, 10.0]).min_row_height(28.0).show(ui, |ui| {
                // O principal: a entrada dele é a das Configurações.
                if ui.add(egui::Button::new(RichText::new(tr(main.label())).strong().color(INK())).frame(false)).on_hover_text(tr("Abrir a pedaleira")).clicked() {
                    act = Some(Do::Go(main));
                }
                let dev = if self.cfg.input.is_empty() { tr("Entrada padrão do sistema").to_string() } else { self.cfg.input.clone() };
                ui.label(RichText::new(super::short(&dev, 44)).color(INK())).on_hover_text(tr("O dispositivo do principal é o de Configurações > Áudio"));
                if main == Instrument::Bateria {
                    ui.label("");
                } else {
                    ui.label(trf("Canal {}", &[&(self.cfg.input_channel + 1)]));
                }
                ui.label(RichText::new(tr("Principal: menor atraso")).color(INK_MUTED()));
                ui.label("");
                widgets::led_meter(ui, self.layers.main_meter, 90.0);
                ui.end_row();

                for i in EXTRAS.into_iter().filter(|i| *i != main) {
                    let on = self.is_layer(i);
                    let mut want = on;
                    ui.horizontal(|ui| widgets::toggle(ui, &mut want, tr(i.label()), PATINA()));
                    if want != on {
                        act = Some(Do::Set(i, want));
                    }
                    let Some(c) = self.settings.layers.get_mut(i.slug()).filter(|_| on) else {
                        ui.end_row();
                        continue;
                    };
                    let before = (c.device.clone(), c.channel);
                    let cur = c.device.clone().unwrap_or_else(|| tr("Escolha o dispositivo.").to_string());
                    egui::ComboBox::from_id_salt(("layer_dev", i.slug())).width(300.0).selected_text(super::short(&cur, 42)).show_ui(ui, |ui| {
                        for (n, _) in &self.layers.inputs {
                            ui.selectable_value(&mut c.device, Some(n.clone()), n);
                        }
                    });
                    if c.device != before.0 {
                        c.channel = 0;
                    }
                    let chans = self.layers.inputs.iter().find(|(n, _)| Some(n) == c.device.as_ref()).map(|x| x.1 as usize).unwrap_or(1).max(c.channel + 1);
                    egui::ComboBox::from_id_salt(("layer_ch", i.slug())).width(84.0).selected_text(trf("Canal {}", &[&(c.channel + 1)])).show_ui(ui, |ui| {
                        for k in 0..chans {
                            ui.selectable_value(&mut c.channel, k, trf("Canal {}", &[&(k + 1)]));
                        }
                    });
                    if (c.device.clone(), c.channel) != before {
                        act = Some(Do::Reopen(i));
                    }
                    ui.add(egui::Slider::new(&mut c.level_db, -40.0..=12.0).suffix(" dB").fixed_decimals(0)).on_hover_text(tr("Volume em relação ao principal"));
                    if super::chip(ui, c.mute, tr("Mudo"), SIGNAL()).clicked() {
                        c.mute = !c.mute;
                    }
                    let y = self.layers.live.entry(i).or_default();
                    y.ctl.level_db.set(c.level_db);
                    y.ctl.mute.store(c.mute, Ordering::Relaxed);
                    ui.horizontal(|ui| {
                        match &y.error {
                            Some(e) if self.running.is_some() => {
                                if ui.button(tr("Tentar de novo")).on_hover_text(e).clicked() {
                                    act = Some(Do::Reopen(i));
                                }
                            }
                            _ => {
                                widgets::led_meter(ui, y.meter, 90.0);
                            }
                        }
                        if ui.button(tr("Pedais")).on_hover_text(tr("Abrir a pedaleira")).clicked() {
                            act = Some(Do::Go(i));
                        }
                    });
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
            let hint = if main == Instrument::Bateria {
                tr("Use fones quando houver microfone: com caixas de som ele capta a saída e apita.")
            } else {
                tr("Use fones quando houver microfone: com caixas de som ele capta a saída e apita. A bateria só toca junto como principal: abra a aba Bateria.")
            };
            ui.label(RichText::new(hint).small().color(INK_MUTED()));
        });
        ui.add_space(10.0);
        match act {
            Some(Do::Set(i, on)) => self.set_layer(i, on),
            Some(Do::Reopen(i)) => {
                self.close_layer(i);
                self.open_layer(i);
            }
            Some(Do::Go(i)) => self.switch_instrument(i),
            Some(Do::Refresh) => self.layers.inputs = layers::list_inputs(),
            None => {}
        }
    }

    /// Nível de um extra, para o botão na faixa de controle.
    pub(crate) fn view_layer_cfg(&mut self) -> Option<&mut LayerCfg> {
        if self.viewing_main() {
            return None;
        }
        self.settings.layers.get_mut(self.instrument.slug())
    }

    pub(crate) fn sync_layer_levels(&mut self) {
        for (i, y) in &self.layers.live {
            if let Some(c) = self.settings.layers.get(i.slug()) {
                y.ctl.level_db.set(c.level_db);
                y.ctl.mute.store(c.mute, Ordering::Relaxed);
            }
        }
    }
}

/// A ponta de gravação de um cabo virtual ou o "som do PC": tocaria em círculo.
fn is_loopback(name: &str) -> bool {
    let n = name.to_lowercase();
    ["cable output", "stereo mix", "mixagem", "monitor of", "voicemeeter", "virtual"].iter().any(|k| n.contains(k))
}
