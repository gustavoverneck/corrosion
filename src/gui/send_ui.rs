//! Painel "Mixer": o volume de cada programa no fone e uma segunda mistura,
//! separada, para chamadas e lives.

use super::App;
use crate::apps::{AppInfo, FeedCtl, Hub, HUSH};
use crate::broadcast::{self, Broadcast, Devices};
use crate::i18n::{tr, trf};
use crate::theme::*;
use crate::widgets;
use eframe::egui::{self, RichText};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

const CABLE_URL: &str = "https://vb-audio.com/Cable/";

/// Saída, microfone e taxa do motor (`None` = áudio do Corrosion desligado).
type OpenKey = (String, Option<String>, Option<u32>);

#[derive(Default)]
pub(crate) struct SendState {
    pub show: bool,
    /// Ligada nesta sessão. Não é salva: ninguém quer abrir o app e já estar no ar.
    pub want: bool,
    pub live: Option<Broadcast>,
    /// Configuração da transmissão aberta (saída, microfone).
    open_key: Option<OpenKey>,
    devices: Option<Devices>,
    level: f32,
    hub: Option<Hub>,
    pub apps: Vec<AppInfo>,
    feeds: BTreeMap<String, Arc<FeedCtl>>,
    /// Medidores que descem devagar: no fone e na transmissão.
    meters: BTreeMap<String, [f32; 2]>,
}

impl App {
    fn refresh_send_devices(&mut self) {
        self.send_out.devices = broadcast::list_devices().ok();
        // Primeira vez: já aponta para o cabo virtual, se houver um.
        if self.settings.send_device.is_none() {
            if let Some(d) = &self.send_out.devices {
                self.settings.send_device = broadcast::best_cable(&d.outputs);
            }
        }
    }

    /// Mostra a aba do mixer.
    pub(crate) fn open_mixer(&mut self) {
        self.open_panel(super::Panel::Send);
        self.refresh_send_devices();
        self.send_out.hub.get_or_insert_with(Hub::start);
    }

    pub(crate) fn close_send(&mut self) {
        if let Some(h) = &self.send_out.hub {
            h.set_sink(None);
        }
        self.send_out.live = None;
        self.send_out.open_key = None;
        self.send_out.level = 0.0;
    }

    /// Mantém a transmissão de acordo com o painel (chamado a cada quadro).
    pub(crate) fn sync_send(&mut self) {
        let s = &self.master.send;
        s.gain_db.set(if self.settings.send_main { self.settings.send_gain_db } else { -120.0 });
        s.mic_db.set(self.settings.send_mic_db);
        s.rhythm.store(self.settings.send_rhythm, Ordering::Relaxed);
        if self.send_out.live.as_ref().is_some_and(|b| b.lost()) {
            self.close_send();
            self.send_out.want = false;
            self.fail(tr("A transmissão parou: o dispositivo foi desconectado ou deu erro. Escolha a saída e ligue de novo."));
            return;
        }
        let sr = self.running.as_ref().map(|r| r.sample_rate);
        let key = self.settings.send_device.clone().filter(|_| self.send_out.want).map(|d| (d, self.settings.send_mic.clone(), sr));
        if key == self.send_out.open_key {
            return;
        }
        self.close_send();
        let Some((dev, mic, _)) = key.clone() else { return };
        let main = self.running.as_ref().map(|r| (r.tap.clone(), r.sample_rate));
        match Broadcast::open(&dev, mic.as_deref(), main, self.master.clone()) {
            Ok((b, feed)) => {
                self.send_out.live = Some(b);
                self.send_out.open_key = key;
                self.send_out.hub.get_or_insert_with(Hub::start).set_sink(Some((feed, dev)));
            }
            Err(e) => {
                self.send_out.want = false;
                self.fail(trf("Não consegui iniciar a transmissão: {}", &[&format!("{e:#}")]));
            }
        }
    }

    /// Programas do computador: lista, medidores e quem vai para a transmissão.
    pub(crate) fn sync_apps(&mut self) {
        // Um "calado só no fone" que sobrou de um fechamento forçado.
        if self.send_out.hub.is_none() && self.settings.apps.values().any(|c| c.hush.is_some()) {
            self.send_out.hub = Some(Hub::start());
        }
        let on_air = self.send_out.live.is_some();
        let st = &mut self.send_out;
        let Some(hub) = &st.hub else { return };
        st.apps = hub.apps();
        let mut keys_changed = false;
        for (k, c) in &self.settings.apps {
            if c.send != st.feeds.contains_key(k) {
                keys_changed = true;
                if c.send {
                    st.feeds.insert(k.clone(), Arc::default());
                } else {
                    st.feeds.remove(k);
                }
            }
            if let Some(f) = st.feeds.get(k) {
                f.gain_db.set(c.send_db);
            }
        }
        if keys_changed {
            hub.set_want(st.feeds.clone());
        }
        for a in &st.apps {
            if let Some(c) = self.settings.apps.get_mut(&a.key) {
                let captured = on_air && c.send && !a.system;
                if captured && a.muted {
                    // O mudo do Windows calaria a captura: troca por quase zero.
                    c.hush = Some(c.hush.unwrap_or(a.volume));
                    hub.set_volume(&a.key, HUSH);
                    hub.set_mute(&a.key, false);
                } else if !captured && c.hush.is_some() {
                    hub.set_mute(&a.key, true);
                    hub.set_volume(&a.key, c.hush.take().unwrap_or(1.0));
                }
            }
            let sent = st.feeds.get(&a.key).map_or(0.0, |f| {
                let p = f.peak.get() * crate::params::db_to_gain(f.gain_db.get());
                f.peak.set(0.0);
                p
            });
            let m = st.meters.entry(a.key.clone()).or_default();
            m[0] = a.peak.max(m[0] * 0.92);
            m[1] = sent.max(m[1] * 0.92);
        }
    }

    /// Ao fechar: quem estava calado só no fone volta a usar o mudo do Windows.
    pub(crate) fn close_mixer(&mut self) {
        self.send_out.want = false;
        self.close_send();
        self.sync_apps();
        self.send_out.hub = None;
    }

    fn silence_app(&mut self, a: &AppInfo) {
        let on_air = self.send_out.live.is_some();
        let Some(hub) = &self.send_out.hub else { return };
        let c = self.settings.apps.entry(a.key.clone()).or_default();
        if let Some(v) = c.hush.take() {
            hub.set_volume(&a.key, v);
        } else if a.muted {
            hub.set_mute(&a.key, false);
        } else if on_air && c.send && !a.system {
            c.hush = Some(a.volume);
            hub.set_volume(&a.key, HUSH);
        } else {
            hub.set_mute(&a.key, true);
        }
    }

    /// A aba do mixer inteira.
    pub(crate) fn ui_mixer(&mut self, ui: &mut egui::Ui) {
        let card = || egui::Frame::new().fill(PANEL()).corner_radius(10).inner_margin(egui::Margin::symmetric(20, 16));
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Programas")).font(display(22.0)).color(INK()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // A faixa do instrumento não aparece aqui; ligar o Corrosion, sim.
                    let on = self.running.is_some();
                    if ui.button(if on { tr("Desligar o Corrosion") } else { tr("Ligar o Corrosion") }).on_hover_text(tr("O mixer funciona mesmo com o áudio do Corrosion desligado")).clicked() {
                        if on {
                            self.stop();
                        } else {
                            self.start();
                        }
                    }
                });
            });
            ui.label(RichText::new(tr("Duas misturas separadas: o que você ouve e o que vai para a transmissão. Programa novo começa fora da transmissão, até você ligar.")).color(INK_MUTED()));
            ui.add_space(12.0);
            self.ui_mixer_rows(ui);
        });
        ui.add_space(12.0);
        card().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Transmissão")).font(display(22.0)).color(INK()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Atualizar lista")).clicked() {
                        self.refresh_send_devices();
                    }
                });
            });
            ui.add_space(8.0);
            self.ui_send_devices(ui);
        });
    }

    fn ui_send_devices(&mut self, ui: &mut egui::Ui) {
        let Some(d) = self.send_out.devices.take() else { return };
        let has_cable = d.outputs.iter().any(|n| broadcast::is_virtual(n));
        let mut refresh = false;
        if !has_cable {
            egui::Frame::new().fill(dim(BRASS(), 0.15)).corner_radius(8).inner_margin(10).show(ui, |ui| {
                ui.label(tr("Nenhum cabo virtual encontrado neste computador. O VB-CABLE é gratuito (aceita doações): instale, reinicie o PC e atualize a lista."));
                ui.horizontal(|ui| {
                    if ui.button(tr("Abrir a página do VB-CABLE")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(CABLE_URL));
                    }
                    refresh |= ui.button(tr("Atualizar lista")).clicked();
                });
            });
            ui.add_space(6.0);
        }
        let main_out = self.cfg.output.clone();
        let live = self.send_out.live.is_some();
        let s = &mut self.settings;
        egui::Grid::new("send").num_columns(4).spacing([14.0, 10.0]).show(ui, |ui| {
            ui.label(tr("Transmitir para"));
            let cur = s.send_device.clone().unwrap_or_else(|| tr("Escolha a saída").to_string());
            egui::ComboBox::from_id_salt("send_out").width(300.0).selected_text(super::short(&cur, 42)).show_ui(ui, |ui| {
                for n in &d.outputs {
                    // A saída principal repetida só dobraria o som com atraso.
                    ui.add_enabled_ui(*n != main_out, |ui| {
                        ui.selectable_value(&mut s.send_device, Some(n.clone()), n);
                    });
                }
            });
            ui.horizontal(|ui| {
                ui.add_enabled_ui(s.send_device.is_some(), |ui| {
                    widgets::toggle(ui, &mut self.send_out.want, tr("No ar"), SIGNAL());
                });
            });
            let p = self.master.send.peak.get();
            self.master.send.peak.set(0.0);
            self.send_out.level = if live { p.max(self.send_out.level * 0.9) } else { 0.0 };
            widgets::led_meter(ui, crate::params::gain_to_db(self.send_out.level), 120.0).on_hover_text(tr("Tudo o que está saindo na transmissão"));
            ui.end_row();

            ui.label(tr("Microfone da fala"));
            let cur = s.send_mic.clone().unwrap_or_else(|| tr("Nenhum").to_string());
            egui::ComboBox::from_id_salt("send_mic").width(300.0).selected_text(super::short(&cur, 42)).show_ui(ui, |ui| {
                ui.selectable_value(&mut s.send_mic, None, tr("Nenhum"));
                for n in d.inputs.iter().filter(|n| !broadcast::is_virtual(n) && !n.to_lowercase().contains("cable output")) {
                    ui.selectable_value(&mut s.send_mic, Some(n.clone()), n);
                }
            })
            .response
            .on_hover_text(tr("Vai só para a transmissão: você não se ouve falando"));
            ui.add_enabled(s.send_mic.is_some(), egui::Slider::new(&mut s.send_mic_db, -40.0..=24.0).suffix(" dB").fixed_decimals(0));
            ui.end_row();
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| widgets::toggle(ui, &mut s.send_rhythm, tr("Incluir ritmo e looper do Corrosion"), PATINA()));
        if s.send_device.as_deref().is_some_and(|n| n.to_lowercase().contains("cable in")) {
            ui.add_space(8.0);
            ui.colored_label(
                BRASS(),
                tr("No app da chamada, escolha “CABLE Output” como microfone, não compartilhe o som do computador e desligue a supressão de ruído e o cancelamento de eco: eles cortam a música."),
            );
        }
        self.send_out.devices = Some(d);
        if refresh {
            self.refresh_send_devices();
        }
    }

    fn ui_mixer_rows(&mut self, ui: &mut egui::Ui) {
        const METER: f32 = 84.0;
        let on_air = self.send_out.live.is_some();
        let apps = self.send_out.apps.clone();
        let mut silence = None;
        // Os dois volumes dividem o que sobra da largura.
        ui.spacing_mut().slider_width = ((ui.available_width() - 720.0) / 2.0).clamp(150.0, 320.0);
        egui::Grid::new("mixer").num_columns(7).spacing([16.0, 12.0]).striped(true).min_row_height(34.0).show(ui, |ui| {
            let head = |ui: &mut egui::Ui, t: &str, c| ui.label(RichText::new(t).font(display(15.0)).color(c));
            ui.label("");
            head(ui, tr("Você ouve"), PATINA());
            ui.label("");
            ui.label("");
            head(ui, tr("Transmissão"), if on_air { SIGNAL() } else { INK_MUTED() });
            ui.label("");
            ui.label("");
            ui.end_row();

            ui.label(RichText::new("Corrosion").strong().color(INK()));
            let mut v = self.master.out_gain_db.get();
            if ui.add(egui::Slider::new(&mut v, -60.0..=36.0).suffix(" dB").fixed_decimals(0)).on_hover_text(tr("Volume de saída do Corrosion (o Mudo cala só o seu fone, sem cortar a transmissão)")).changed() {
                self.master.out_gain_db.set(v);
            }
            let mute = self.master.mute.load(Ordering::Relaxed);
            if super::chip(ui, mute, tr("Mudo"), SIGNAL()).on_hover_text(tr("O volume e o mudo do Corrosion valem também para a transmissão")).clicked() {
                self.master.mute.store(!mute, Ordering::Relaxed);
            }
            widgets::led_meter(ui, if self.running.is_some() { self.meter_out } else { -90.0 }, METER);
            let s = &mut self.settings;
            ui.horizontal(|ui| widgets::toggle(ui, &mut s.send_main, tr("Vai"), SIGNAL()));
            ui.add_enabled(s.send_main, egui::Slider::new(&mut s.send_gain_db, -40.0..=12.0).suffix(" dB").fixed_decimals(0));
            ui.label("");
            ui.end_row();

            for a in apps.iter().filter(|a| !a.system).chain(apps.iter().filter(|a| a.system)) {
                let hush = self.settings.apps.get(&a.key).and_then(|c| c.hush);
                let silent = a.muted || hush.is_some();
                let name = if a.system { tr("Sons do sistema") } else { &a.name };
                ui.label(RichText::new(super::short(name, 24)).color(if silent { INK_MUTED() } else { INK() })).on_hover_text(&a.key);
                let mut v = hush.unwrap_or(a.volume) * 100.0;
                if ui.add(egui::Slider::new(&mut v, 0.0..=100.0).suffix(" %").fixed_decimals(0)).on_hover_text(tr("O mesmo volume do mixer do Windows. Não muda a transmissão")).changed() {
                    match self.settings.apps.get_mut(&a.key).and_then(|c| c.hush.as_mut()) {
                        Some(h) => *h = v * 0.01,
                        // Com a transmissão ligada, zero de verdade calaria a captura.
                        None => {
                            if let Some(h) = &self.send_out.hub {
                                h.set_volume(&a.key, (v * 0.01).max(HUSH));
                            }
                        }
                    }
                }
                if super::chip(ui, silent, tr("Mudo"), SIGNAL()).on_hover_text(tr("Só para você: a transmissão continua")).clicked() {
                    silence = Some(a.clone());
                }
                let [m0, m1] = self.send_out.meters.get(&a.key).copied().unwrap_or_default();
                widgets::led_meter(ui, crate::params::gain_to_db(m0), METER);
                if a.system {
                    ui.label(RichText::new(tr("Não pode ser transmitido")).small().color(INK_MUTED()));
                    ui.end_row();
                    continue;
                }
                // Só cria o registro quando algo muda.
                let mut c = self.settings.apps.get(&a.key).cloned().unwrap_or_default();
                let before = c.clone();
                ui.horizontal(|ui| widgets::toggle(ui, &mut c.send, tr("Vai"), SIGNAL()));
                ui.add_enabled(c.send, egui::Slider::new(&mut c.send_db, -40.0..=12.0).suffix(" dB").fixed_decimals(0));
                if c != before {
                    self.settings.apps.insert(a.key.clone(), c.clone());
                }
                ui.horizontal(|ui| {
                    if c.send {
                        widgets::led_meter(ui, crate::params::gain_to_db(if on_air { m1 } else { 0.0 }), METER);
                        if let Some(e) = &a.error {
                            ui.label(RichText::new(tr("Não capturou")).small().color(SIGNAL())).on_hover_text(trf("{}\nPrecisa do Windows 10 versão 2004 ou mais novo.", &[e]));
                        } else if let Some(b) = &a.brings {
                            ui.label(RichText::new(trf("Leva junto o som de {}", &[b])).small().color(BRASS())).on_hover_text(tr("Esse programa foi aberto por este. Feche e abra pelo menu Iniciar para separar"));
                        }
                    }
                });
                ui.end_row();
            }
        });
        if let Some(a) = silence {
            self.silence_app(&a);
        }
        if apps.iter().all(|a| a.system) {
            ui.add_space(4.0);
            ui.label(RichText::new(if cfg!(windows) { tr("Os programas aparecem aqui quando tocam algum som.") } else { tr("O controle por programa só existe no Windows.") }).color(INK_MUTED()));
        }
    }
}
