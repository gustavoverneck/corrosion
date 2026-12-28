//! Interface gráfica (egui). Nada aqui roda na thread de áudio.
//!
//! Organização da janela, de cima para baixo:
//! - barra do app: nome, abas de instrumento, preset e configurações;
//! - faixa de controle, na ordem do sinal: ligar, entrada, ferramentas, saída e
//!   indicadores;
//! - área principal: avisos, afinador (opcional), pedaleira e editor do pedal;
//! - painel de baixo: ritmo, looper e gravação, lado a lado;
//! - barra de status.

mod board;
mod deck;
mod device_ui;
mod drums_ui;
pub(crate) mod settings_ui;
mod hiss_ui;
mod layers_ui;
mod send_ui;
mod studio_ui;
mod tuner_ui;
mod update_ui;

use crate::chain::{build_slot, Instrument, Preset, RtControl, SlotSpec, VstUi};
use crate::files::{self, BrowserResult, FolderTarget, Purpose, Request};
use crate::engine::{self, Cmd, DeviceConfig, DeviceList, Master, Running, Slot, Stats};
use crate::i18n::{self, tr, trf};
use crate::params::{gain_to_db, ParamDef, SlotShared};
use crate::recorder::{Event, Recorder};
use crate::settings::{Session, Settings};
use crate::theme::*;
use crate::tuner::Tuner;
use crate::widgets::{self, Icon};
use eframe::egui::{self, vec2, Align, Color32, Layout, RichText, Stroke};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) struct UiSlot {
    pub spec: SlotSpec,
    pub shared: Arc<SlotShared>,
    pub vst: Option<VstUi>,
    pub warning: Option<String>,
    /// Está na cadeia que está tocando agora.
    pub loaded: bool,
    pub error: Option<String>,
}

/// Painéis de ajuste da área central. Só um fica aberto por vez.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Panel {
    Layers,
    Studio,
    Hiss,
    Send,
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    General,
    Audio,
    Recording,
    Folders,
    Shortcuts,
    About,
}

pub(crate) enum ToastAction {
    Reveal(PathBuf),
    UndoRemove(usize, SlotSpec),
    /// Baixar o volume de saída tantos dB.
    Lower(f32),
}

pub(crate) struct Toast {
    text: String,
    error: bool,
    action: Option<ToastAction>,
    born: Instant,
}

pub(crate) struct RecCountdown {
    pub beats_left: u32,
    pub last_beat: u32,
    pub was_running: bool,
    pub was_metro: bool,
}

pub struct App {
    pub(crate) settings: Settings,
    saved_settings: Settings,
    pub(crate) cfg: DeviceConfig,
    pub(crate) hosts: Vec<String>,
    pub(crate) devices: Option<DeviceList>,
    pub(crate) preset: Preset,
    pub(crate) preset_path: Option<PathBuf>,
    /// Como o preset estava ao abrir/salvar: para saber se há mudanças não salvas.
    clean: Option<Preset>,
    pub(crate) dirty: bool,
    dirty_checked: Instant,
    pub(crate) slots: Vec<UiSlot>,
    pub(crate) master: Arc<Master>,
    pub(crate) stats: Arc<Stats>,
    pub(crate) running: Option<Running>,
    /// Gravações terminando depois que o áudio foi desligado.
    finishing: Vec<Recorder>,
    graveyard: Vec<RtControl>,
    pub(crate) status: String,
    pub(crate) error: Option<String>,
    toasts: Vec<Toast>,
    pub(crate) meter_in: f32,
    pub(crate) meter_out: f32,
    pub(crate) cpu: f32,
    pub(crate) limiting: f32,
    overload: crate::dsp::limiter::Overload,
    polled: Instant,
    pub(crate) tuner: Tuner,
    pub(crate) show_tuner: bool,
    pub(crate) hiss: hiss_ui::HissState,
    pub(crate) send_out: send_ui::SendState,
    pub(crate) selected: Option<usize>,
    pub(crate) settings_open: bool,
    pub(crate) page: Page,
    pub(crate) pending_cfg: DeviceConfig,
    pub(crate) taps: Vec<Instant>,
    pub(crate) show_editor: bool,
    pub(crate) patterns: Vec<crate::rhythm::Pattern>,
    pub(crate) copy_from: usize,
    pub(crate) show_diag: bool,
    /// Aba à vista. Pode ser a do principal ou a de um que toca junto.
    pub(crate) instrument: Instrument,
    pub(crate) main_inst: Instrument,
    pub(crate) layers: layers_ui::LayersState,
    pub(crate) studio: studio_ui::StudioState,
    /// Levar a rolagem até os controles do pedal escolhido / até o topo.
    pub(crate) reveal_inspector: bool,
    pub(crate) scroll_top: bool,
    /// Pedaleiras das outras abas, guardadas enquanto não estão à vista.
    boards: HashMap<Instrument, (Preset, Option<PathBuf>)>,
    pub(crate) transpose: i32,
    pub(crate) last_take: Vec<PathBuf>,
    pub(crate) drag_from: Option<usize>,
    title: String,
    zoom: f32,
    pub(crate) updater: crate::updater::Updater,
    pub(crate) update_seen: crate::updater::State,
    pub(crate) update_prompt: bool,
    pub(crate) update_manual: bool,
    /// Reinicia o app depois de fechar (para usar a versão recém-instalada).
    pub(crate) restart_requested: bool,
    // ---- aba Bateria
    pub(crate) drum: crate::drumkit::DrumSetup,
    /// 0 = peças/microfones, 1 = efeitos da mixagem.
    pub(crate) drum_view: u8,
    pub(crate) drum_sel: usize,
    pub(crate) mic_sel: usize,
    pub(crate) learn: Option<usize>,
    pub(crate) learn_seq: u32,
    pub(crate) midi_conn: Option<crate::midi::MidiConn>,
    pub(crate) midi_ports: Vec<String>,
    pub(crate) midi_seen: u32,
    pub(crate) midi_flash: f32,
    pub(crate) hit_seen: [u32; crate::drumkit::NUM_PIECES],
    pub(crate) flash: [f32; crate::drumkit::NUM_PIECES],
    pub(crate) mic_meter: [f32; crate::drumkit::MAX_MICS],
    /// Amostras .wav já carregadas (ficam na memória enquanto o app está aberto).
    pub(crate) samples: HashMap<PathBuf, (&'static [f32], f32)>,
    /// Pedido de arquivo feito pela interface (atendido no fim do quadro).
    pub(crate) file_req: Option<Request>,
    /// Navegador de arquivos aberto (Android).
    browser: Option<files::Browser>,
    /// Tema já aplicado ao egui (muda quando o das configurações muda).
    applied_theme: String,
    /// Cena (snapshot) ativa no preset atual (0..3).
    pub(crate) active_scene: Option<usize>,
    /// Ação aguardando mensagem MIDI no modo "Aprender MIDI".
    pub(crate) midi_learn: Option<crate::midi::MidiAction>,
    /// Contagem regressiva de 1 compasso antes de iniciar a gravação.
    pub(crate) rec_countdown: Option<RecCountdown>,
    /// Faixa de acompanhamento (backing track) carregada.
    pub(crate) backing_track: Option<Arc<crate::backing::BackingTrack>>,
    pub(crate) backing_path: Option<PathBuf>,
}

impl App {
    /// `cli`: preset passado na linha de comando (tem prioridade sobre a sessão).
    pub fn new(cli: Option<(Preset, PathBuf)>) -> Self {
        let mut settings = Settings::load();
        i18n::set_lang(settings.language);
        let cfg = settings.audio.clone().unwrap_or_default();
        let master = Arc::new(Master::new(0.0, -6.0));
        master.limiter.store(settings.limiter, Ordering::Relaxed);
        master.rhythm.copy_into_custom(&crate::rhythm::builtin_patterns()[1]);

        // Pedaleiras: sessão anterior, se pedido; senão as iniciais de cada instrumento.
        let mut boards: HashMap<Instrument, (Preset, Option<PathBuf>)> = HashMap::new();
        let mut instrument = Instrument::Guitarra;
        let mut principal = None;
        if settings.restore_session {
            if let Some(s) = Session::load() {
                instrument = s.instrument;
                principal = s.principal;
                for (_, (p, path)) in s.boards {
                    boards.insert(p.instrumento, (p, path));
                }
            }
        }
        if let Some(i) = settings.start_instrument {
            instrument = i;
        }
        if let Some((p, path)) = cli {
            instrument = p.instrumento;
            boards.insert(p.instrumento, (p, Some(path)));
        }
        // A aba aberta é de um que toca junto? Então o principal é outro.
        let is_extra = settings.layers.get(instrument.slug()).is_some_and(|c| c.on) && instrument != Instrument::Bateria;
        let main_inst = principal.filter(|p| is_extra && *p != instrument).unwrap_or(instrument);
        if let Some(c) = settings.layers.get_mut(main_inst.slug()) {
            c.on = false;
        }
        let (preset, path) = boards.remove(&main_inst).unwrap_or_else(|| (main_inst.default_preset(), None));
        let mut tuner = Tuner::new(48000.0);
        tuner.ref_hz = settings.tuner_ref;

        let mut app = Self {
            saved_settings: settings.clone(),
            hosts: engine::host_names(),
            devices: None,
            pending_cfg: cfg.clone(),
            cfg,
            preset: Preset::default(),
            preset_path: None,
            clean: None,
            dirty: false,
            dirty_checked: Instant::now(),
            slots: Vec::new(),
            master,
            stats: Arc::new(Stats::default()),
            running: None,
            finishing: Vec::new(),
            graveyard: Vec::new(),
            status: tr("Parado. Clique em Ligar para começar a tocar.").into(),
            error: None,
            toasts: Vec::new(),
            file_req: None,
            browser: None,
            applied_theme: String::new(),
            active_scene: None,
            midi_learn: None,
            rec_countdown: None,
            backing_track: None,
            backing_path: None,
            meter_in: -90.0,
            meter_out: -90.0,
            cpu: 0.0,
            limiting: 0.0,
            overload: Default::default(),
            polled: Instant::now(),
            tuner,
            show_tuner: false,
            hiss: Default::default(),
            send_out: Default::default(),
            selected: None,
            settings_open: false,
            page: Page::General,
            taps: Vec::new(),
            show_editor: false,
            patterns: crate::rhythm::builtin_patterns(),
            copy_from: 1,
            show_diag: false,
            instrument: main_inst,
            main_inst,
            layers: Default::default(),
            studio: Default::default(),
            reveal_inspector: false,
            scroll_top: false,
            boards,
            transpose: 0,
            last_take: Vec::new(),
            drag_from: None,
            title: String::new(),
            zoom: 0.0,
            updater: Default::default(),
            update_seen: crate::updater::State::Idle,
            update_prompt: false,
            update_manual: false,
            restart_requested: false,
            drum: Default::default(),
            drum_view: 0,
            drum_sel: 0,
            mic_sel: 0,
            learn: None,
            learn_seq: 0,
            midi_conn: None,
            midi_ports: crate::midi::ports(),
            midi_seen: 0,
            midi_flash: 0.0,
            hit_seen: [0; crate::drumkit::NUM_PIECES],
            flash: [0.0; crate::drumkit::NUM_PIECES],
            mic_meter: [-90.0; crate::drumkit::MAX_MICS],
            samples: HashMap::new(),
            settings,
        };
        app.apply_hiss();
        if let Some(port) = app.settings.midi_port.clone() {
            // Conecta à entrada MIDI da última vez, se ela estiver ligada.
            if app.midi_ports.contains(&port) {
                if let Ok(c) = crate::midi::connect(&port, app.master.drums.clone()) {
                    app.midi_conn = Some(c);
                }
            }
        }
        app.load_preset_with(preset, path, true);
        app.park_layers();
        app.show_board(instrument);
        app.refresh_devices();
        if app.settings.auto_start {
            app.start();
        }
        // Procura versão nova no máximo a cada 6 horas (só avisa; instalar é pergunta).
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if app.settings.check_updates && !crate::platform::ANDROID && now.saturating_sub(app.settings.last_update_check) > 6 * 3600 {
            app.settings.last_update_check = now;
            app.updater.check(false);
        }
        app
    }

    pub(crate) fn refresh_devices(&mut self) {
        match engine::list_devices(&self.pending_cfg.host) {
            Ok(d) => self.devices = Some(d),
            Err(e) => self.fail(trf("Não consegui listar os dispositivos: {}", &[&format!("{e:#}")])),
        }
    }

    /// Abre um painel de ajuste e fecha os outros: são tarefas de um momento, e
    /// empilhados empurrariam a pedaleira para longe. Clicar de novo fecha.
    pub(crate) fn open_panel(&mut self, which: Panel) {
        let flags = [
            (Panel::Layers, &mut self.layers.show),
            (Panel::Studio, &mut self.studio.show),
            (Panel::Hiss, &mut self.hiss.show),
            (Panel::Send, &mut self.send_out.show),
        ];
        for (p, on) in flags {
            *on = p == which && !*on;
            self.scroll_top |= *on;
        }
    }

    /// Diz ao detector de tom quem ouvir (a cada quadro).
    fn sync_key(&mut self) {
        use crate::chain::SlotKind;
        use crate::dsp::effects::BuiltinKind;
        let on = self.running.is_some() && self.sounding().contains(&Instrument::Voz) && {
            self.board_of(Instrument::Voz).is_some_and(|s| {
                s.iter().any(|s| matches!(s.spec.kind, SlotKind::Nativo { efeito: BuiltinKind::AutoTune }) && !s.shared.bypassed() && s.shared.p(crate::dsp::voice::TUNE_AUTO) > 0.5)
            })
        };
        // Quem faz acordes ajuda mais; a bateria não tem tom.
        let who = [Instrument::Guitarra, Instrument::Baixo, Instrument::Sax].into_iter().find(|i| self.sounding().contains(i));
        let shift = who.and_then(|i| self.board_of(i)).map_or(0.0, |s| {
            let pitch = s.iter().filter(|s| matches!(s.spec.kind, SlotKind::Nativo { efeito: BuiltinKind::Pitch }) && !s.shared.bypassed());
            pitch.filter(|s| s.shared.p(2) > 50.0).map(|s| s.shared.p(0).round()).sum::<f32>()
        });
        let src = who.map_or(crate::keyfind::NO_SOURCE, |i| if i == self.main_inst { 0 } else { layers_ui::id_of(i) as i32 });
        crate::keyfind::KEY.src.store(src, Ordering::Relaxed);
        crate::keyfind::KEY.shift.store(shift as i32, Ordering::Relaxed);
        crate::keyfind::KEY.active.store(on, Ordering::Relaxed);
    }

    // ------------------------------------------------------------ mensagens

    fn lower_volume(&mut self, db: f32) {
        let v = self.master.out_gain_db.get();
        self.master.out_gain_db.set((v - db).max(-60.0));
    }

    pub(crate) fn notify(&mut self, text: impl Into<String>, action: Option<ToastAction>) {
        // Sem gerenciador de arquivos para abrir (Android): o aviso fica só com o texto.
        let action = action.filter(|a| crate::platform::can_reveal() || !matches!(a, ToastAction::Reveal(_)));
        self.toasts.push(Toast { text: text.into(), error: false, action, born: Instant::now() });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub(crate) fn fail(&mut self, text: impl Into<String>) {
        let text = text.into();
        if crate::platform::ANDROID {
            crate::platform::log(&format!("erro: {text}"));
        }
        self.error = Some(text);
    }

    // ------------------------------------------------------------ áudio

    pub(crate) fn start(&mut self) {
        self.stop();
        self.error = None;
        if !crate::platform::has_mic_permission() {
            crate::platform::request_permissions();
            self.fail(tr("O Corrosion precisa do microfone para ouvir o instrumento. Permita o acesso e ligue o áudio de novo."));
            return;
        }
        let sr = match engine::resolve_sample_rate(&self.cfg) {
            Ok(sr) => sr,
            Err(e) => {
                self.fail(format!("{e:#}"));
                return;
            }
        };
        let mut problems = Vec::new();
        let chain = self.main_chain(sr as f32, &mut problems);
        self.stats = Arc::new(Stats::default());
        match engine::start(&self.cfg, sr, chain, self.master.clone(), self.stats.clone()) {
            Ok(r) => {
                self.tuner = Tuner::new(r.sample_rate as f32);
                self.tuner.ref_hz = self.settings.tuner_ref;
                self.status = tr("Tocando.").into();
                crate::platform::log(&format!("áudio ligado: {} | {} → {} | {} Hz, buffer {:?}", self.cfg.host, self.cfg.input, self.cfg.output, r.sample_rate, r.buffer));
                self.running = Some(r);
                self.sync_drums();
                if !problems.is_empty() {
                    self.fail(trf("Não carregou: {}", &[&problems.join(", ")]));
                }
                self.open_layers();
            }
            Err(e) => {
                self.fail(trf("Não consegui abrir a placa de som: {}", &[&format!("{e:#}")]));
                self.release_plugins();
            }
        }
    }

    pub(crate) fn stop(&mut self) {
        // A transmissão fecha antes; volta sozinha se o áudio for religado.
        self.close_send();
        self.stop_layers();
        if let Some(mut r) = self.running.take() {
            // A gravação em andamento fecha os arquivos sozinha; a mensagem chega depois.
            if let Some(rec) = r.recorder.take() {
                rec.stop();
                self.finishing.push(rec);
            }
            drop(r);
            self.status = tr("Parado.").into();
        }
        self.release_plugins();
    }

    /// Libera os plugins VST3 na thread que os criou (esta), depois das streams.
    fn release_plugins(&mut self) {
        for s in self.slots.iter_mut().chain(self.layers.parked.values_mut().flat_map(|b| b.slots.iter_mut())) {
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

    pub(crate) fn send(&mut self, cmd: Cmd) {
        if let Some(r) = self.running.as_mut() {
            if r.cmds.push(cmd).is_err() {
                self.fail(tr("Fila de comandos cheia; tente de novo."));
            }
        }
    }

    pub(crate) fn recorder(&self) -> Option<&Recorder> {
        self.running.as_ref().and_then(|r| r.recorder.as_ref())
    }

    pub(crate) fn is_recording(&self) -> bool {
        self.recorder().is_some_and(|r| r.status.recording.load(Ordering::Relaxed))
    }

    // ------------------------------------------------------------ pedais

    pub(crate) fn insert_slot(&mut self, idx: usize, spec: SlotSpec) {
        let mut ui = UiSlot::idle(spec);
        let idx = idx.min(self.slots.len());
        if let Some(sr) = self.running.as_ref().map(|r| r.sample_rate).filter(|_| self.view_live()) {
            match build_slot(&ui.spec, sr as f32) {
                Ok(b) => {
                    ui.shared = b.shared.clone();
                    ui.vst = b.vst;
                    ui.warning = b.warning;
                    ui.loaded = true;
                    let ei = self.engine_index(idx);
                    self.send(Cmd::Insert(self.view_target(), ei, Slot { proc: b.proc, shared: b.shared }));
                }
                Err(e) => {
                    self.fail(format!("{e:#}"));
                    return;
                }
            }
        }
        self.slots.insert(idx, ui);
        self.selected = Some(idx);
    }

    pub(crate) fn add_slot(&mut self, spec: SlotSpec) {
        use crate::chain::SlotKind;
        use crate::dsp::effects::BuiltinKind::*;
        // Pitch e pré de microfone soam melhor com o sinal limpo: entram no começo.
        let first = matches!(spec.kind, SlotKind::Nativo { efeito: Pitch | MicPre | AutoTune });
        let idx = if first { 0 } else { self.slots.len() };
        self.insert_slot(idx, spec);
    }

    pub(crate) fn replace_slot(&mut self, i: usize, spec: SlotSpec) {
        if i >= self.slots.len() {
            return;
        }
        if self.slots[i].loaded {
            let ei = self.engine_index(i);
            self.send(Cmd::Remove(self.view_target(), ei));
        }
        let mut old = self.slots.remove(i);
        if let Some(v) = old.vst.take() {
            self.graveyard.push(v.control);
        }
        self.insert_slot(i, spec);
    }

    pub(crate) fn remove_slot(&mut self, i: usize) {
        if self.slots[i].loaded {
            let ei = self.engine_index(i);
            self.send(Cmd::Remove(self.view_target(), ei));
        }
        self.selected = match self.selected {
            Some(sel) if sel == i => None,
            Some(sel) if sel > i => Some(sel - 1),
            other => other,
        };
        let mut s = self.slots.remove(i);
        s.sync_spec();
        let name = board::pedal_name(&s.spec.kind);
        if let Some(v) = s.vst.take() {
            self.graveyard.push(v.control);
        }
        self.notify(trf("{} removido.", &[&name]), Some(ToastAction::UndoRemove(i, s.spec)));
    }

    /// Leva o pedal `from` para a posição `to` (índices da lista atual).
    pub(crate) fn move_slot(&mut self, from: usize, to: usize) {
        let n = self.slots.len();
        if from >= n || to >= n || from == to {
            return;
        }
        let loaded = self.slots[from].loaded;
        let ei_from = self.engine_index(from);
        let s = self.slots.remove(from);
        self.slots.insert(to, s);
        if loaded {
            let ei_to = self.engine_index(to);
            if ei_from != ei_to {
                self.send(Cmd::Move(self.view_target(), ei_from, ei_to));
            }
        }
        self.selected = Some(to);
    }

    // ------------------------------------------------------------ medições

    fn poll(&mut self) {
        let stats = self.stats.clone();
        let decay = |cur: f32, new_db: f32| if new_db > cur { new_db } else { (cur - 1.5).max(new_db) };
        self.layers.main_meter = decay(self.layers.main_meter, gain_to_db(stats.in_peak.get()));
        self.meter_out = decay(self.meter_out, gain_to_db(stats.out_peak.get()));
        stats.in_peak.set(0.0);
        stats.out_peak.set(0.0);
        self.cpu = self.cpu * 0.8 + stats.cpu.get() * 0.2;
        stats.cpu.set(0.0);
        self.limiting = -gain_to_db(stats.limit_gain.get().max(1e-6));
        stats.limit_gain.set(1.0);
        let dt = self.polled.elapsed().as_secs_f32().min(0.2);
        self.polled = Instant::now();
        if let Some(db) = self.overload.feed(self.limiting, dt) {
            if !self.toasts.iter().any(|t| matches!(t.action, Some(ToastAction::Lower(_)))) {
                self.notify(trf("O som está passando {} dB do teto e o limitador o está achatando.", &[&format!("{db:.0}")]), Some(ToastAction::Lower(db)));
            }
        }

        self.poll_layers();
        self.poll_studio();
        self.poll_midi_ctl();
        self.poll_countdown();
        self.sync_key();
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
            if self.hiss.learning.is_some() {
                self.feed_hiss(&buf);
            }
            if self.show_tuner {
                self.tuner.push(buf);
                self.tuner.analyze();
            }
        } else {
            self.hiss.learning = None;
        }
        if freed {
            self.graveyard.retain_mut(|c| !c.service_teardown());
        }
        if self.stats.stream_error.swap(false, Ordering::Relaxed) {
            self.fail(tr("A placa de som parou de responder (desconectada?). Ligue o áudio de novo."));
        }
        if self.stats.realtime_denied.swap(false, Ordering::Relaxed) {
            crate::platform::log("modo de baixa latência recusado pelo sistema");
            self.notify(tr("O sistema não liberou o modo de baixa latência: o som funciona, com um pouco mais de atraso."), None);
        }
        self.master.tuner.store((self.show_tuner || self.hiss.learning.is_some()) && self.running.is_some(), Ordering::Relaxed);

        // Gravações: avisos de arquivo salvo (inclusive as que terminaram após desligar).
        let mut events = Vec::new();
        if let Some(rec) = self.recorder() {
            while let Some(e) = rec.poll() {
                events.push(e);
            }
        }
        self.finishing.retain(|rec| {
            let mut done = false;
            while let Some(e) = rec.poll() {
                done = true;
                events.push(e);
            }
            !done && rec.busy()
        });
        for e in events {
            match e {
                Event::Saved(paths) => {
                    let name = paths.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect::<Vec<_>>().join(", ");
                    let first = paths.first().cloned();
                    self.last_take = paths;
                    self.notify(trf("Gravação salva: {}", &[&name]), first.map(ToastAction::Reveal));
                }
                Event::Failed(msg) => self.fail(trf("A gravação falhou: {}", &[&msg])),
            }
        }
    }

    // ------------------------------------------------------------ presets

    pub(crate) fn current_preset(&mut self) -> Preset {
        let mut slots = std::mem::take(&mut self.slots);
        let p = self.snapshot(self.instrument, &mut slots, &self.preset, self.transpose);
        self.slots = slots;
        p
    }

    /// O preset de um instrumento que está tocando, como está agora.
    pub(crate) fn snapshot(&self, inst: Instrument, slots: &mut [UiSlot], base: &Preset, transpose: i32) -> Preset {
        for s in slots.iter_mut() {
            s.sync_spec();
        }
        let main = inst == self.main_inst;
        Preset {
            nome: base.nome.clone(),
            instrumento: inst,
            // Um extra tem canal e volume próprios, no painel "Tocar junto".
            canal_entrada: if main { Some(self.cfg.input_channel) } else { base.canal_entrada },
            transposicao: transpose,
            ganho_entrada_db: match self.layers.live.get(&inst) {
                Some(y) if !main => y.ctl.gain_db.get(),
                _ => self.master.in_gain_db.get(),
            },
            volume_saida_db: if main { self.master.out_gain_db.get() } else { base.volume_saida_db },
            blocos: slots.iter().map(|s| s.spec.clone()).collect(),
            ritmo: Some(crate::chain::RhythmPreset::capture(&self.master.rhythm)),
            bateria: if inst == Instrument::Bateria {
                let mut d = self.drum.clone();
                self.master.drums.capture_mics(&mut d);
                Some(d)
            } else {
                None
            },
            cenas: base.cenas.clone(),
        }
    }

    pub(crate) fn load_preset(&mut self, p: Preset, path: Option<PathBuf>) {
        self.load_preset_with(p, path, true);
    }

    /// Troca de aba: guarda a pedaleira atual e mostra a do outro instrumento.
    /// O ritmo não muda (é compartilhado entre as abas).
    pub(crate) fn switch_instrument(&mut self, to: Instrument) {
        self.send_out.show = false;
        if to == self.instrument {
            return;
        }
        if self.sounding().contains(&to) {
            // Já está tocando: só muda a pedaleira à vista.
            self.show_board(to);
        } else {
            // Entra no lugar do principal; os que tocam junto continuam.
            self.show_board(self.main_inst);
            let current = self.current_preset();
            self.boards.insert(self.instrument, (current, self.preset_path.clone()));
            let (next, path) = self.boards.remove(&to).unwrap_or_else(|| (to.default_preset(), None));
            self.instrument = to;
            self.main_inst = to;
            self.load_preset_with(next, path, false);
        }
        self.save_session();
    }

    fn load_preset_with(&mut self, p: Preset, path: Option<PathBuf>, apply_rhythm: bool) {
        if p.instrumento != self.instrument {
            // Um preset de outro instrumento abre na aba dele.
            if self.sounding().contains(&p.instrumento) {
                self.show_board(p.instrumento);
            } else {
                self.show_board(self.main_inst);
                let current = self.current_preset();
                self.boards.insert(self.instrument, (current, self.preset_path.clone()));
                self.instrument = p.instrumento;
                self.main_inst = p.instrumento;
            }
        }
        let main = self.viewing_main();
        // Com o áudio ligado e os mesmos canais de entrada, troca os pedais sem
        // reiniciar a placa: o som não corta e a gravação continua.
        let new_drum = if p.instrumento == Instrument::Bateria { p.bateria.clone().unwrap_or_default() } else { self.drum.clone() };
        let wanted = if p.instrumento == Instrument::Bateria && new_drum.modo == crate::drumkit::DrumMode::Microfonada && !new_drum.microfones.is_empty() {
            let ch: Vec<usize> = new_drum.microfones.iter().take(crate::drumkit::MAX_MICS).map(|m| m.canal).collect();
            (ch[0], ch[1..].to_vec())
        } else {
            (p.canal_entrada.unwrap_or(self.cfg.input_channel), Vec::new())
        };
        // Um extra nunca reinicia a placa: a entrada dele não vem do preset.
        let hot = if main { self.running.is_some() && wanted == (self.cfg.input_channel, self.cfg.extra_channels.clone()) } else { self.view_live() };
        let was_running = self.running.is_some();
        if hot {
            let loaded = self.slots.iter().filter(|s| s.loaded).count();
            let t = self.view_target();
            for _ in 0..loaded {
                self.send(Cmd::Remove(t, 0));
            }
            for mut s in std::mem::take(&mut self.slots) {
                if let Some(v) = s.vst.take() {
                    self.graveyard.push(v.control);
                }
            }
        } else if main {
            self.stop();
        }
        if main {
            self.cfg.input_channel = wanted.0;
            self.cfg.extra_channels = wanted.1;
            self.master.out_gain_db.set(p.volume_saida_db);
        }
        if p.instrumento == Instrument::Bateria {
            self.drum = new_drum;
            self.master.drums.apply_levels(&self.drum);
            self.learn = None;
        }
        self.transpose = p.transposicao;
        self.view_gain().set(p.ganho_entrada_db);
        if apply_rhythm {
            if let Some(r) = &p.ritmo {
                r.apply(&self.master.rhythm);
            }
        }
        self.slots = Vec::new();
        if hot {
            for spec in p.blocos.iter().cloned() {
                let i = self.slots.len();
                self.insert_slot(i, spec.clone());
                if self.slots.len() == i {
                    // Não carregou (arquivo sumido, plugin com defeito): fica na lista com o erro.
                    let mut ui = UiSlot::idle(spec);
                    ui.error = self.error.take();
                    self.slots.push(ui);
                }
            }
        } else {
            self.slots = p.blocos.iter().cloned().map(UiSlot::idle).collect();
        }
        self.selected = None;
        self.preset = p;
        self.preset_path = path;
        self.clean = Some(self.current_preset());
        self.dirty = false;
        if was_running && !hot && main {
            self.start();
        } else {
            self.sync_drums();
        }
    }

    pub(crate) fn save_to(&mut self, p: PathBuf) {
        let pr = self.current_preset();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match pr.save(&p) {
            Ok(()) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.notify(trf("Preset salvo: {}", &[&name]), Some(ToastAction::Reveal(p.clone())));
                self.settings.push_recent(p.clone());
                self.preset_path = Some(p);
                self.clean = Some(pr);
                self.dirty = false;
            }
            Err(e) => self.fail(format!("{e:#}")),
        }
    }

    pub(crate) fn save(&mut self) {
        match self.preset_path.clone() {
            Some(p) => self.save_to(p),
            None => self.save_as(),
        }
    }

    pub(crate) fn save_as(&mut self) {
        let folder = self.settings.folders.presets.clone();
        let _ = std::fs::create_dir_all(&folder);
        self.file_req = Some(Request::save(Purpose::SavePreset, tr("Preset do Corrosion"), "json", Some(folder), format!("{}.json", self.preset.nome)));
    }

    pub(crate) fn open_dialog(&mut self) {
        let folder = self.settings.folders.presets.clone();
        self.file_req = Some(Request::open(Purpose::OpenPreset, tr("Preset do Corrosion"), &["json"], Some(folder)));
    }

    /// Atende o pedido de arquivo: janela do sistema no desktop, navegador
    /// dentro do app no Android.
    fn handle_files(&mut self, ctx: &egui::Context) {
        if let Some(req) = self.file_req.take() {
            // CORROSION_FILE_BROWSER=1 mostra no desktop o navegador do Android (para testes).
            #[cfg(not(target_os = "android"))]
            if std::env::var_os("CORROSION_FILE_BROWSER").is_none() {
                if let Some(p) = files::pick_native(&req) {
                    self.on_file(req.purpose, p);
                }
                return;
            }
            self.browser = Some(files::Browser::new(req));
        }
        if let Some(b) = self.browser.as_mut() {
            match b.ui(ctx) {
                BrowserResult::Pending => {}
                BrowserResult::Cancel => self.browser = None,
                BrowserResult::Done(p) => {
                    let purpose = b.req.purpose.clone();
                    self.browser = None;
                    self.on_file(purpose, p);
                }
            }
        }
    }

    fn on_file(&mut self, purpose: Purpose, p: PathBuf) {
        use crate::chain::SlotKind;
        let spec = |kind| SlotSpec { kind, desligado: false, valores: vec![] };
        match purpose {
            Purpose::AddNam => self.add_slot(spec(SlotKind::Nam { arquivo: p })),
            Purpose::AddIr => self.add_slot(spec(SlotKind::Ir { arquivo: p, arquivo2: None })),
            Purpose::AddIr2(idx) => {
                if let Some(slot) = self.slots.get_mut(idx) {
                    slot.sync_spec();
                    let mut sp = slot.spec.clone();
                    if let SlotKind::Ir { arquivo2, .. } = &mut sp.kind {
                        *arquivo2 = Some(p);
                    }
                    self.replace_slot(idx, sp);
                }
            }
            Purpose::ExportBundle => {
                let pr = self.current_preset();
                match pr.export_bundle(&p) {
                    Ok(()) => self.notify(trf("Pacote exportado: {}", &[&p.file_name().unwrap_or_default().to_string_lossy()]), Some(ToastAction::Reveal(p))),
                    Err(e) => self.fail(format!("{e:#}")),
                }
            }
            Purpose::ImportBundle => {
                let dest = self.settings.folders.presets.clone();
                match Preset::import_bundle(&p, &dest) {
                    Ok((pr, path)) => {
                        let name = pr.nome.clone();
                        self.settings.push_recent(path.clone());
                        self.load_preset(pr, Some(path));
                        self.notify(trf("Pacote importado: {}", &[&name]), None);
                    }
                    Err(e) => self.fail(format!("{e:#}")),
                }
            }
            Purpose::OpenBackingTrack => self.load_backing_track(p),
            Purpose::AddVst => self.add_slot(spec(SlotKind::Vst3 { arquivo: p, parametros: vec![] })),
            Purpose::OpenPreset => self.open_path(p),
            Purpose::SavePreset => self.save_to(p),
            Purpose::DrumSample(i) => self.set_piece_file(i, p),
            Purpose::Folder(t) => {
                let f = &mut self.settings.folders;
                match t {
                    FolderTarget::Presets => f.presets = p,
                    FolderTarget::Recordings => f.recordings = p,
                    FolderTarget::Nam => f.nam = Some(p),
                    FolderTarget::Ir => f.ir = Some(p),
                    FolderTarget::Vst3 => f.vst3 = Some(p),
                }
            }
        }
    }

    pub(crate) fn open_path(&mut self, p: PathBuf) {
        match Preset::load(&p) {
            Ok(pr) => {
                self.settings.push_recent(p.clone());
                self.load_preset(pr, Some(p));
            }
            Err(e) => {
                self.settings.recent_presets.retain(|x| *x != p);
                self.fail(format!("{e:#}"));
            }
        }
    }

    pub(crate) fn save_session(&mut self) {
        if !self.settings.restore_session {
            return;
        }
        let mut s = Session { instrument: self.instrument, principal: Some(self.main_inst), boards: Default::default() };
        let current = self.current_preset();
        s.boards.insert(self.instrument.slug().into(), (current, self.preset_path.clone()));
        let mut parked = std::mem::take(&mut self.layers.parked);
        for (i, b) in parked.iter_mut() {
            let p = self.snapshot(*i, &mut b.slots, &b.preset, b.transpose);
            s.boards.insert(i.slug().into(), (p, b.path.clone()));
        }
        self.layers.parked = parked;
        for (i, (p, path)) in &self.boards {
            s.boards.insert(i.slug().into(), (p.clone(), path.clone()));
        }
        if let Err(e) = s.save() {
            eprintln!("não salvei a sessão: {e:#}");
        }
    }

    pub(crate) fn load_backing_track(&mut self, path: PathBuf) {
        let sr = self.running.as_ref().map(|r| r.sample_rate as f32).unwrap_or(self.cfg.sample_rate as f32);
        match crate::backing::BackingTrack::load(&path, sr) {
            Ok(tr) => {
                let name = tr.name.clone();
                let arc = Arc::new(tr);
                self.backing_path = Some(path);
                self.backing_track = Some(arc.clone());
                self.send(Cmd::SetBacking(Some(arc)));
                self.notify(trf("Faixa carregada: {}", &[&name]), None);
            }
            Err(e) => self.fail(format!("{e:#}")),
        }
    }

    pub(crate) fn clear_backing_track(&mut self) {
        self.backing_track = None;
        self.backing_path = None;
        self.send(Cmd::SetBacking(None));
    }

    // ------------------------------------------------------------ cenas e MIDI

    pub(crate) fn save_scene(&mut self, idx: usize) {
        while self.preset.cenas.len() <= idx {
            let n = self.preset.cenas.len() + 1;
            self.preset.cenas.push(crate::chain::Scene { nome: format!("{n}"), estados: Vec::new() });
        }
        let estados: Vec<(bool, Vec<f32>)> = self.slots.iter().map(|s| (s.shared.bypassed(), s.shared.values())).collect();
        self.preset.cenas[idx].estados = estados;
        self.active_scene = Some(idx);
        self.dirty = true;
        self.notify(trf("Cena {} salva.", &[&(idx + 1)]), None);
    }

    pub(crate) fn apply_scene(&mut self, idx: usize) {
        let Some(scene) = self.preset.cenas.get(idx) else { return };
        if scene.estados.is_empty() {
            return;
        }
        // Troca instantânea só por atômicos (com o crossfade suave de 5 ms por pedal).
        for (slot, (bypassed, vals)) in self.slots.iter().zip(scene.estados.iter()) {
            slot.shared.bypass.store(*bypassed, Ordering::Relaxed);
            for (p, &v) in slot.shared.params.iter().zip(vals.iter()) {
                p.set(v);
            }
        }
        self.active_scene = Some(idx);
    }

    fn run_midi_action(&mut self, act: crate::midi::MidiAction) {
        use crate::midi::MidiAction::*;
        match act {
            ToggleSlot(i) => {
                if let Some(s) = self.slots.get(i) {
                    let b = !s.shared.bypassed();
                    s.shared.bypass.store(b, Ordering::Relaxed);
                }
            }
            Scene(i) => self.apply_scene(i),
            LooperMain => {
                if self.running.is_some() {
                    self.master.rhythm.loop_cmd.store(crate::rhythm::CMD_MAIN, Ordering::Relaxed);
                }
            }
            LooperStop => {
                if self.running.is_some() {
                    self.master.rhythm.loop_cmd.store(crate::rhythm::CMD_STOP, Ordering::Relaxed);
                }
            }
            LooperUndo => {
                if self.running.is_some() {
                    self.master.rhythm.loop_cmd.store(crate::rhythm::CMD_UNDO, Ordering::Relaxed);
                }
            }
            BypassAll => {
                let b = &self.master.bypass_all;
                b.store(!b.load(Ordering::Relaxed), Ordering::Relaxed);
            }
            Mute => {
                let m = &self.master.mute;
                m.store(!m.load(Ordering::Relaxed), Ordering::Relaxed);
            }
            Record => self.toggle_recording(),
            RhythmToggle => {
                if self.running.is_some() {
                    let r = &self.master.rhythm.running;
                    r.store(!r.load(Ordering::Relaxed), Ordering::Relaxed);
                }
            }
            TapTempo => self.tap_tempo(),
        }
    }

    fn poll_midi_ctl(&mut self) {
        let mut evs = Vec::new();
        if let Some(conn) = &self.midi_conn {
            while let Ok(ev) = conn.rx.try_recv() {
                evs.push(ev);
            }
        }
        for ev in evs {
            if let Some(act) = self.midi_learn {
                if let Some(bind) = crate::midi::MidiBinding::from_event(ev, act) {
                    let lbl = bind.label();
                    self.settings.midi_bindings.retain(|b| b.action != act);
                    self.settings.midi_bindings.push(bind);
                    self.midi_learn = None;
                    self.notify(trf("MIDI aprendido: {}", &[&lbl]), None);
                }
                continue;
            }
            let actions: Vec<_> = self.settings.midi_bindings.iter().filter(|b| b.matches(ev)).map(|b| b.action).collect();
            for act in actions {
                self.run_midi_action(act);
            }
        }
    }

    fn poll_countdown(&mut self) {
        let Some(mut cd) = self.rec_countdown.take() else { return };
        if self.running.is_none() {
            return;
        }
        let rc = &self.master.rhythm;
        let beat = rc.beat.load(Ordering::Relaxed);
        if beat != cd.last_beat {
            cd.last_beat = beat;
            if cd.beats_left > 1 {
                cd.beats_left -= 1;
                self.rec_countdown = Some(cd);
            } else {
                // Fim da contagem: restaura estado do metrônomo se não estava ligado e inicia gravação.
                if !cd.was_running && !self.settings.recording.start_rhythm {
                    rc.running.store(false, Ordering::Relaxed);
                }
                if !cd.was_metro {
                    rc.metro_on.store(false, Ordering::Relaxed);
                }
                self.start_recording_now();
            }
        } else {
            self.rec_countdown = Some(cd);
        }
    }

    // ------------------------------------------------------------ gravação

    pub(crate) fn toggle_recording(&mut self) {
        if self.rec_countdown.is_some() {
            if let Some(cd) = self.rec_countdown.take() {
                let rc = &self.master.rhythm;
                if !cd.was_running {
                    rc.running.store(false, Ordering::Relaxed);
                }
                if !cd.was_metro {
                    rc.metro_on.store(false, Ordering::Relaxed);
                }
            }
            return;
        }
        let Some(rec) = self.recorder() else {
            self.fail(tr("Ligue o áudio para gravar."));
            return;
        };
        if rec.status.recording.load(Ordering::Relaxed) {
            rec.stop();
            return;
        }
        if rec.status.converting.load(Ordering::Relaxed) {
            self.notify(tr("Aguarde: a gravação anterior ainda está sendo convertida."), None);
            return;
        }
        if self.settings.recording.count_in {
            let rc = &self.master.rhythm;
            let was_running = rc.running.load(Ordering::Relaxed);
            let was_metro = rc.metro_on.load(Ordering::Relaxed);
            let beats = rc.beats_in_bar.load(Ordering::Relaxed).clamp(2, 8);
            rc.metro_on.store(true, Ordering::Relaxed);
            rc.running.store(true, Ordering::Relaxed);
            let cur = rc.beat.load(Ordering::Relaxed);
            self.rec_countdown = Some(RecCountdown { beats_left: beats, last_beat: cur, was_running, was_metro });
            return;
        }
        self.start_recording_now();
    }

    fn start_recording_now(&mut self) {
        let Some(rec) = self.recorder() else {
            self.fail(tr("Ligue o áudio para gravar."));
            return;
        };
        let names: Vec<&str> = self.sounding().iter().map(|i| tr(i.label())).collect();
        let base = format!("{} {}", names.join(" + "), chrono::Local::now().format("%Y-%m-%d %Hh%M %Ss"));
        let folder = self.settings.folders.recordings.clone();
        // Bateria microfonada: o "sinal direto" vira um arquivo por microfone.
        let tracks: Vec<String> = if self.main_inst == Instrument::Bateria && self.drum.modo == crate::drumkit::DrumMode::Microfonada {
            self.drum.microfones.iter().map(|m| m.nome.clone()).collect()
        } else {
            Vec::new()
        };
        match rec.start(&self.settings.recording, &folder, &base, &tracks) {
            Ok(()) => {
                if self.settings.recording.start_rhythm {
                    self.master.rhythm.running.store(true, Ordering::Relaxed);
                }
            }
            Err(e) => self.fail(format!("{e:#}")),
        }
    }

    // ------------------------------------------------------------ desenho

    fn ui_header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.set_min_height(44.0);
            let (r, _) = ui.allocate_exact_size(vec2(26.0, 30.0), egui::Sense::hover());
            widgets::paint_logo(ui.painter(), egui::Rect::from_center_size(r.center(), vec2(30.0, 30.0)), PATINA());
            ui.label(RichText::new("Corrosion").font(display(26.0)).color(INK()));
            ui.add_space(18.0);

            // Abas de instrumento: cada uma com a sua pedaleira.
            let mut switch_to = None;
            let together = self.has_layers();
            let sounding = self.sounding();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (n, inst) in Instrument::ALL.into_iter().enumerate() {
                    let sel = inst == self.instrument && !self.send_out.show;
                    let text = RichText::new(tr(inst.label())).font(display(16.0)).color(if sel { INK() } else { INK_MUTED() });
                    let b = egui::Button::new(text).fill(if sel { PLATE_HI() } else { Color32::TRANSPARENT }).stroke(Stroke::NONE).min_size(vec2(78.0, 32.0)).corner_radius(6);
                    let mut tip = trf("Pedaleira de {} (Ctrl+{})", &[&tr(inst.label()).to_lowercase(), &(n + 1)]);
                    if together {
                        tip.push('\n');
                        tip.push_str(&if sounding.contains(&inst) {
                            tr("Tocando junto").to_string()
                        } else {
                            trf("Entra no lugar de {}", &[&tr(self.main_inst.label()).to_lowercase()])
                        });
                    }
                    let r = ui.add(b).on_hover_text(tip);
                    if together && sounding.contains(&inst) {
                        ui.painter().circle_filled(egui::pos2(r.rect.right() - 7.0, r.rect.top() + 7.0), 3.5, if self.running.is_some() { PATINA() } else { INK_MUTED() });
                    }
                    if sel {
                        let y = r.rect.bottom() + 3.0;
                        ui.painter().line_segment([egui::pos2(r.rect.left() + 12.0, y), egui::pos2(r.rect.right() - 12.0, y)], Stroke::new(2.0_f32, PATINA()));
                    }
                    if r.clicked() && !sel {
                        switch_to = Some(inst);
                    }
                }
                if !crate::platform::ANDROID {
                    self.ui_mixer_tab(ui);
                }
            });
            if let Some(to) = switch_to {
                self.switch_instrument(to);
            }
            let wide = ui.available_width() > 610.0;
            if !self.send_out.show && chip(ui, together || self.layers.show, if wide { tr("Tocar junto") } else { "+" }, PATINA())
                .on_hover_text(tr("Mais de um instrumento ao mesmo tempo, cada um no seu dispositivo"))
                .clicked()
            {
                self.toggle_layers_panel();
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::Gear, tr("Configurações"), None, INK()).on_hover_text(tr("Idioma, placa de som, gravação, pastas e atalhos (Ctrl+,)")).clicked() {
                    self.pending_cfg = self.cfg.clone();
                    self.settings_open = true;
                }
                ui.add_space(8.0);
                // Preset é da pedaleira: na aba do mixer não faz sentido.
                if !self.send_out.show {
                    self.ui_preset_menu(ui);
                    widgets::caption(ui, "Preset");
                    ui.add_space(8.0);
                }
                self.ui_update_chip(ui);
            });
        });
    }

    /// Aba do mixer, separada das de instrumento. Fica vermelha com a
    /// transmissão no ar, para isso ser visto de qualquer aba.
    fn ui_mixer_tab(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        let (line, _) = ui.allocate_exact_size(vec2(1.0, 20.0), egui::Sense::hover());
        ui.painter().rect_filled(line, 0.0, PLATE_HI());
        ui.add_space(8.0);
        let (sel, live) = (self.send_out.show, self.send_out.live.is_some());
        let col = if live { SIGNAL() } else if sel { INK() } else { INK_MUTED() };
        let text = RichText::new(tr("Mixer")).font(display(16.0)).color(col);
        let fill = if sel { PLATE_HI() } else if live { dim(SIGNAL(), 0.2) } else { Color32::TRANSPARENT };
        let r = ui.add(egui::Button::new(text).fill(fill).stroke(Stroke::NONE).min_size(vec2(78.0, 32.0)).corner_radius(6));
        if live {
            ui.painter().circle_filled(egui::pos2(r.rect.right() - 7.0, r.rect.top() + 7.0), 3.5, SIGNAL());
        }
        if sel {
            let y = r.rect.bottom() + 3.0;
            ui.painter().line_segment([egui::pos2(r.rect.left() + 12.0, y), egui::pos2(r.rect.right() - 12.0, y)], Stroke::new(2.0_f32, if live { SIGNAL() } else { PATINA() }));
        }
        let tip = tr("O volume de cada programa, no seu fone e na transmissão (chamadas e lives)");
        let r = r.on_hover_text(if live { format!("{}\n{tip}", tr("No ar")) } else { tip.to_string() });
        if r.clicked() && !sel {
            self.open_mixer();
        }
    }

    fn ui_preset_menu(&mut self, ui: &mut egui::Ui) {
        let name = if self.dirty { format!("{} •", self.preset.nome) } else { self.preset.nome.clone() };
        let btn = egui::Button::new(RichText::new(name).font(display(17.0))).min_size(vec2(180.0, 32.0)).corner_radius(6);
        let mut action: Option<&str> = None;
        let mut open_recent: Option<PathBuf> = None;
        let mut ready: Option<Preset> = None;
        let resp = egui::containers::menu::MenuButton::from_button(btn).ui(ui, |ui| {
            ui.set_min_width(260.0);
            widgets::caption(ui, "Nome do preset");
            ui.add(egui::TextEdit::singleline(&mut self.preset.nome).desired_width(240.0));
            ui.separator();
            if ui.add(egui::Button::new(tr("Salvar")).shortcut_text("Ctrl+S")).clicked() {
                action = Some("save");
                ui.close();
            }
            if ui.button(tr("Salvar como…")).clicked() {
                action = Some("save_as");
                ui.close();
            }
            if ui.add(egui::Button::new(tr("Abrir…")).shortcut_text("Ctrl+O")).clicked() {
                action = Some("open");
                ui.close();
            }
            ui.separator();
            if ui.button(tr("Exportar pacote…")).on_hover_text(tr("Salva o preset com os arquivos NAM e IR embutidos num único arquivo")).clicked() {
                action = Some("export_bundle");
                ui.close();
            }
            if ui.button(tr("Importar pacote…")).on_hover_text(tr("Abre um pacote de preset com NAM e IR embutidos")).clicked() {
                action = Some("import_bundle");
                ui.close();
            }
            if !self.settings.recent_presets.is_empty() {
                ui.menu_button(tr("Abertos recentemente"), |ui| {
                    for p in &self.settings.recent_presets {
                        let label = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                        if ui.button(label).on_hover_text(p.display().to_string()).clicked() {
                            open_recent = Some(p.clone());
                            ui.close();
                        }
                    }
                });
            }
            ui.separator();
            if ui.add(egui::Button::new(tr("Pedaleira vazia"))).on_hover_text(tr("Começa sem nenhum pedal")).clicked() {
                action = Some("empty");
                ui.close();
            }
            if ui.button(trf("Pedaleira inicial de {}", &[&tr(self.instrument.label()).to_lowercase()])).clicked() {
                action = Some("default");
                ui.close();
            }
            for p in Preset::ready_made(self.instrument) {
                if ui.button(trf("Preset pronto: {}", &[&p.nome])).clicked() {
                    ready = Some(p);
                    ui.close();
                }
            }
        });
        let tip = match &self.preset_path {
            Some(p) => p.display().to_string(),
            None => tr("Ainda não foi salvo em arquivo").to_string(),
        };
        let tip = if self.dirty { format!("{tip}\n{}", tr("Há mudanças não salvas.")) } else { tip };
        resp.0.on_hover_text(tip);
        match action {
            Some("save") => self.save(),
            Some("save_as") => self.save_as(),
            Some("open") => self.open_dialog(),
            Some("export_bundle") => {
                let folder = self.settings.folders.presets.clone();
                let _ = std::fs::create_dir_all(&folder);
                self.file_req = Some(Request::save(
                    Purpose::ExportBundle,
                    tr("Pacote de preset"),
                    "corbundle.json",
                    Some(folder),
                    format!("{}.corbundle.json", self.preset.nome),
                ));
            }
            Some("import_bundle") => {
                let folder = self.settings.folders.presets.clone();
                self.file_req = Some(Request::open(Purpose::ImportBundle, tr("Pacote de preset"), &["json"], Some(folder)));
            }
            Some("empty") => {
                let p = Preset { nome: tr("Novo").into(), instrumento: self.instrument, blocos: vec![], ritmo: None, ..self.instrument.default_preset() };
                self.load_preset(p, None);
            }
            Some("default") => self.load_preset(Preset { ritmo: None, ..self.instrument.default_preset() }, None),
            _ => {}
        }
        if let Some(p) = ready {
            self.load_preset(p, None);
        }
        if let Some(p) = open_recent {
            self.open_path(p);
        }
    }

    /// Faixa de controle, na ordem do sinal.
    fn ui_strip(&mut self, ui: &mut egui::Ui) {
        let narrow = ui.available_width() < 1300.0;
        let meter_w = if narrow { 78.0 } else { 118.0 };
        ui.horizontal(|ui| {
            ui.set_min_height(56.0);
            let running = self.running.is_some();
            let (txt, fill, fg) = if running { (tr("Desligar"), PLATE_HI(), INK()) } else { (tr("Ligar"), PATINA(), BG()) };
            if widgets::icon_button(ui, Icon::Power, txt, Some(fill), fg)
                .on_hover_text(if running { tr("Para o áudio") } else { tr("Abre a placa de som e começa a tocar") })
                .clicked()
            {
                if running {
                    self.stop();
                } else {
                    self.start();
                }
            }
            ui.add_space(14.0);
            ui.separator();

            // Entrada
            const IN_DEF: ParamDef = ParamDef::lin("Ganho", -24.0, 24.0, 0.0, "dB");
            const OUT_DEF: ParamDef = ParamDef::lin("Volume", -60.0, 36.0, -6.0, "dB");
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                widgets::caption(ui, "Entrada");
                widgets::led_meter(ui, self.meter_in, meter_w).on_hover_text(tr("Nível que chega da placa. Fique longe do vermelho."));
                self.ui_input_pick(ui, meter_w);
            });
            let mut ig = self.view_gain().get();
            if widgets::knob(ui, egui::Id::new("m_in"), &IN_DEF, &mut ig, 30.0, PATINA()).changed() {
                self.view_gain().set(ig);
            }
            if let Some(c) = self.view_layer_cfg() {
                const LV_DEF: ParamDef = ParamDef::lin("Nível", -40.0, 12.0, 0.0, "dB");
                widgets::knob(ui, egui::Id::new("m_lv"), &LV_DEF, &mut c.level_db, 30.0, PATINA()).on_hover_text(tr("Volume em relação ao principal"));
            }
            ui.separator();

            // Ferramentas
            if chip(ui, self.show_tuner, tr("Afinador"), PATINA()).on_hover_text(tr("Mostra o afinador (T)")).clicked() {
                self.show_tuner = !self.show_tuner;
            }
            let direct = self.master.bypass_all.load(Ordering::Relaxed);
            if chip(ui, direct, tr("Som direto"), BRASS()).on_hover_text(tr("Desliga todos os pedais de uma vez; ritmo e looper continuam (B)")).clicked() {
                self.master.bypass_all.store(!direct, Ordering::Relaxed);
            }
            let mute = self.master.mute.load(Ordering::Relaxed);
            if chip(ui, mute, tr("Mudo"), SIGNAL()).on_hover_text(tr("Silencia a saída (M)")).clicked() {
                self.master.mute.store(!mute, Ordering::Relaxed);
            }
            if self.instrument == Instrument::Voz
                && chip(ui, self.studio.show, tr("Estúdio"), PATINA()).on_hover_text(tr("Modos de voz prontos para cada estilo de música")).clicked()
            {
                self.open_panel(Panel::Studio);
            }
            let hiss_on = self.settings.hiss_on && !self.settings.hiss_tones.is_empty();
            if self.viewing_main() && chip(ui, self.hiss.show || hiss_on, tr("Chiado"), PATINA())
                .on_hover_text(if hiss_on { tr("Removendo os apitos do ruído. Clique para ajustar") } else { tr("Remove apitos finos do ruído da guitarra") })
                .clicked()
            {
                self.open_panel(Panel::Hiss);
            }
            if ui.add_enabled(running, egui::Button::new(tr("Cortar caudas"))).on_hover_text(tr("Silencia delays e reverbs na hora")).clicked() {
                self.send(Cmd::ResetAll);
            }
            ui.separator();

            // Saída
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                widgets::caption(ui, "Saída");
                widgets::led_meter(ui, self.meter_out, meter_w);
                self.ui_output_pick(ui, meter_w);
            });
            let mut og = self.master.out_gain_db.get();
            if widgets::knob(ui, egui::Id::new("m_out"), &OUT_DEF, &mut og, 30.0, PATINA()).changed() {
                self.master.out_gain_db.set(og);
            }

            ui.separator();
            ui.spacing_mut().item_spacing.x = if narrow { 11.0 } else { 18.0 };
            if let Some(r) = &self.running {
                let cb = self.stats.callback_frames.load(Ordering::Relaxed);
                readout(ui, &format!("{:.1} ms", r.latency_ms(self.cfg.safety, cb) + if self.settings.limiter { crate::dsp::limiter::LOOK_MS } else { 0.0 }), tr("latência"), INK())
                    .on_hover_text(tr("Entrada + saída + margem. O conversor da placa soma 1 a 2 ms."));
                let cpu_col = if self.cpu > 0.8 { SIGNAL() } else if self.cpu > 0.5 { BRASS() } else { INK() };
                readout(ui, &format!("{:.0}%", self.cpu * 100.0), if narrow { "CPU" } else { tr("processamento") }, cpu_col)
                    .on_hover_text(tr("Quanto do tempo de cada bloco de áudio o processamento usa. Acima de 100% o som estala."));
                let x = self.stats.failures();
                let col = if x > 0 { BRASS() } else { INK_MUTED() };
                if readout(ui, &x.to_string(), tr("falhas"), col).on_hover_text(tr("Cortes no áudio. Clique para ver o diagnóstico.")).clicked() {
                    self.show_diag = true;
                }
                if self.limiting > 0.5 {
                    let r = readout(ui, &format!("−{:.0} dB", self.limiting), tr("limitador"), BRASS());
                    if r.on_hover_text(tr("O limitador de proteção está segurando o volume. Clique para baixar o volume de saída.")).clicked() {
                        self.lower_volume(self.limiting.ceil());
                    }
                }
            } else {
                ui.label(RichText::new(tr("Áudio desligado")).color(INK_MUTED()));
            }
            // Na janela estreita o tempo de gravação já aparece no painel de baixo.
            if self.is_recording() && !narrow {
                let rec = self.recorder().unwrap();
                let secs = rec.status.frames.load(Ordering::Relaxed) as f32 / rec.sample_rate as f32;
                let blink = (ui.input(|i| i.time) * 2.0) as i64 % 2 == 0;
                if readout(ui, &clock(secs), tr("gravando"), if blink { SIGNAL() } else { dim(SIGNAL(), 0.6) }).on_hover_text(tr("Clique para parar a gravação (R)")).clicked() {
                    self.toggle_recording();
                }
            }
        });
    }

    fn ui_status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.set_min_height(22.0);
            let min = self.settings.deck_min;
            if !self.send_out.show {
            if ui
                .small_button(if min { tr("Abrir painel") } else { tr("Recolher painel") })
                .on_hover_text(tr("Ritmo, looper e gravação numa linha só: sobra mais espaço para a pedaleira"))
                .clicked()
            {
                self.settings.deck_min = !min;
                let _ = self.settings.save();
            }
            }
            ui.label(RichText::new(&self.status).small().color(INK_MUTED()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).small().color(INK_MUTED()));
                if let Some(r) = &self.running {
                    let buf = self.stats.callback_frames.load(Ordering::Relaxed);
                    let mut info = format!("{} kHz · {} {} · {}", r.sample_rate as f32 / 1000.0, buf, tr("amostras"), self.cfg.host);
                    if let Some(n) = &r.note {
                        info = format!("{info} · {n}");
                    }
                    ui.label(RichText::new(info).small().color(INK_MUTED()));
                } else {
                    ui.label(RichText::new(trf("{} · {}", &[&self.cfg.host, &short(&self.cfg.output, 40)])).small().color(INK_MUTED()));
                }
            });
        });
    }

    fn ui_error_banner(&mut self, ui: &mut egui::Ui) {
        let Some(e) = self.error.clone() else { return };
        egui::Frame::new().fill(dim(SIGNAL(), 0.16)).stroke(Stroke::new(1.0_f32, dim(SIGNAL(), 0.6))).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(e).color(INK()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(tr("Dispensar")).clicked() {
                        self.error = None;
                    }
                });
            });
        });
        ui.add_space(8.0);
    }

    fn ui_toasts(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| t.born.elapsed() < Duration::from_secs(if t.action.is_some() { 9 } else { 5 }));
        if self.toasts.is_empty() {
            return;
        }
        let mut act: Option<usize> = None;
        let mut close: Option<usize> = None;
        egui::Area::new(egui::Id::new("toasts")).anchor(egui::Align2::RIGHT_BOTTOM, vec2(-18.0, -170.0)).order(egui::Order::Foreground).show(ctx, |ui| {
            for (i, t) in self.toasts.iter().enumerate() {
                egui::Frame::new()
                    .fill(PANEL())
                    .stroke(Stroke::new(1.0_f32, if t.error { SIGNAL() } else { PATINA() }))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.horizontal(|ui| {
                            ui.label(&t.text);
                            match &t.action {
                                Some(ToastAction::Reveal(_)) => {
                                    if ui.button(tr("Mostrar na pasta")).clicked() {
                                        act = Some(i);
                                    }
                                }
                                Some(ToastAction::UndoRemove(..)) => {
                                    if ui.button(tr("Desfazer")).clicked() {
                                        act = Some(i);
                                    }
                                }
                                Some(ToastAction::Lower(db)) => {
                                    if ui.button(trf("Baixar {} dB", &[&format!("{db:.0}")])).clicked() {
                                        act = Some(i);
                                    }
                                }
                                None => {}
                            }
                            let (r, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), egui::Sense::click());
                            widgets::paint_icon(ui.painter(), Icon::Close, r.center(), 16.0, if resp.hovered() { INK() } else { INK_MUTED() });
                            if resp.on_hover_text(tr("Fechar")).clicked() {
                                close = Some(i);
                            }
                        });
                    });
                ui.add_space(6.0);
            }
        });
        if let Some(i) = act {
            let t = self.toasts.remove(i);
            match t.action {
                Some(ToastAction::Reveal(p)) => reveal(&p),
                Some(ToastAction::UndoRemove(idx, spec)) => self.insert_slot(idx, spec),
                Some(ToastAction::Lower(db)) => self.lower_volume(db),
                None => {}
            }
        } else if let Some(i) = close {
            self.toasts.remove(i);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let cmd = |k| KeyboardShortcut::new(Modifiers::COMMAND, k);
        if ctx.input_mut(|i| i.consume_shortcut(&cmd(Key::S))) {
            self.save();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&cmd(Key::O))) {
            self.open_dialog();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&cmd(Key::Comma))) {
            self.pending_cfg = self.cfg.clone();
            self.settings_open = true;
        }
        for (n, k) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5].into_iter().enumerate() {
            if ctx.input_mut(|i| i.consume_shortcut(&cmd(k))) {
                self.switch_instrument(Instrument::ALL[n]);
            }
        }
        for (n, k) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4].into_iter().enumerate() {
            if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::ALT, k))) {
                self.apply_scene(n);
            }
        }
        if ctx.egui_wants_keyboard_input() || self.settings_open {
            return;
        }
        let pressed = |k| ctx.input(|i| i.key_pressed(k) && i.modifiers.is_none());
        if pressed(Key::Space) && self.running.is_some() {
            self.master.rhythm.loop_cmd.store(crate::rhythm::CMD_MAIN, Ordering::Relaxed);
        }
        if pressed(Key::R) {
            self.toggle_recording();
        }
        if pressed(Key::T) {
            self.show_tuner = !self.show_tuner;
        }
        if pressed(Key::B) {
            let b = &self.master.bypass_all;
            b.store(!b.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        if pressed(Key::M) {
            let m = &self.master.mute;
            m.store(!m.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        if pressed(Key::P) && self.running.is_some() {
            let r = &self.master.rhythm.running;
            r.store(!r.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        if let Some(i) = self.selected.filter(|&i| i < self.slots.len()) {
            if pressed(Key::Delete) {
                self.remove_slot(i);
            } else if ctx.input(|x| x.key_pressed(Key::ArrowLeft) && x.modifiers.ctrl) && i > 0 {
                self.move_slot(i, i - 1);
            } else if ctx.input(|x| x.key_pressed(Key::ArrowRight) && x.modifiers.ctrl) && i + 1 < self.slots.len() {
                self.move_slot(i, i + 1);
            } else if pressed(Key::Escape) {
                self.selected = None;
            }
        }
    }

    /// Guarda as configurações quando algo muda.
    fn persist_settings(&mut self, ctx: &egui::Context) {
        if self.settings != self.saved_settings {
            if self.settings.language != self.saved_settings.language {
                i18n::set_lang(self.settings.language);
            }
            self.master.limiter.store(self.settings.limiter, Ordering::Relaxed);
            self.tuner.ref_hz = self.settings.tuner_ref;
            if let Err(e) = self.settings.save() {
                self.fail(trf("Não consegui salvar as configurações: {}", &[&format!("{e:#}")]));
            }
            self.saved_settings = self.settings.clone();
        }
        if self.applied_theme != self.settings.theme {
            self.applied_theme = self.settings.theme.clone();
            crate::theme::set(&ctx, &self.applied_theme);
        }
        // No Android a tela pode ser menor que a interface: ajusta zoom e alvos de toque.
        let fit = if crate::platform::ANDROID {
            ctx.global_style_mut(|st| {
                st.spacing.interact_size.y = 36.0;
                st.spacing.button_padding = vec2(10.0, 6.0);
            });
            let r = ctx.content_rect();
            let z = ctx.zoom_factor();
            let w = r.width() * z;
            let h = r.height() * z;
            // No celular em pé (largura < 900), o painel empilha verticalmente, então cabe com zoom maior.
            let target_w = if w < 900.0 { 760.0 } else { 1200.0 };
            (w / target_w).min(h / 680.0).clamp(0.45, 1.0)
        } else {
            1.0
        };
        let want = self.settings.ui_scale * fit;
        if (self.zoom - want).abs() > 1e-2 {
            self.zoom = want;
            ctx.set_zoom_factor(self.zoom);
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        if self.dirty_checked.elapsed() > Duration::from_millis(400) {
            self.dirty_checked = Instant::now();
            let cur = self.current_preset();
            self.dirty = self.clean.as_ref().is_some_and(|c| *c != cur);
        }
        let title = format!("{}{} · {} · Corrosion", self.preset.nome, if self.dirty { " •" } else { "" }, tr(self.instrument.label()));
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

/// Botão de liga/desliga com moldura: aceso na cor `on_col` quando ligado.
fn chip(ui: &mut egui::Ui, on: bool, text: &str, on_col: Color32) -> egui::Response {
    let fg = if on { BG() } else { INK() };
    let b = egui::Button::new(RichText::new(text).color(fg))
        .fill(if on { on_col } else { PLATE() })
        .stroke(Stroke::new(1.0_f32, if on { on_col } else { PLATE_HI() }))
        .min_size(vec2(0.0, 30.0))
        .corner_radius(6);
    ui.add(b)
}

pub(crate) fn readout(ui: &mut egui::Ui, value: &str, label: &str, col: Color32) -> egui::Response {
    let r = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add(egui::Label::new(RichText::new(value).font(display(19.0)).color(col)).extend());
            ui.add(egui::Label::new(RichText::new(label).small().color(INK_MUTED())).extend());
        })
        .response;
    ui.interact(r.rect, r.id.with("click"), egui::Sense::click())
}

pub(crate) fn clock(secs: f32) -> String {
    let s = secs.max(0.0) as u32;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

pub(crate) fn short(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    } else {
        s.to_string()
    }
}

/// Abre o gerenciador de arquivos mostrando o arquivo (ou a pasta).
pub(crate) fn reveal(p: &Path) {
    crate::platform::reveal(p);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll();
        self.poll_updates();
        self.persist_settings(&ctx);
        self.shortcuts(&ctx);
        // Android: não desenhar embaixo da barra de tarefas/navegação.
        let ppp = ctx.pixels_per_point();
        let [il, it, ir, ib] = crate::platform::insets_px().map(|v| v / ppp);
        let blank = egui::Frame::new().fill(BG());
        if it > 0.5 {
            egui::Panel::top("inset_top").exact_size(it).frame(blank).show_separator_line(false).show_inside(ui, |_| {});
        }
        if ib > 0.5 {
            egui::Panel::bottom("inset_bottom").exact_size(ib).frame(blank).show_separator_line(false).show_inside(ui, |_| {});
        }
        if il > 0.5 {
            egui::Panel::left("inset_left").exact_size(il).frame(blank).show_separator_line(false).resizable(false).show_inside(ui, |_| {});
        }
        if ir > 0.5 {
            egui::Panel::right("inset_right").exact_size(ir).frame(blank).show_separator_line(false).resizable(false).show_inside(ui, |_| {});
        }
        egui::Panel::top("header")
            .frame(egui::Frame::new().fill(PANEL()).inner_margin(egui::Margin { left: 18, right: 18, top: 8, bottom: 6 }))
            .show_inside(ui, |ui| self.ui_header(ui));
        // No mixer, a faixa do instrumento e o painel de baixo saem da frente.
        let mixer = self.send_out.show;
        if !mixer {
        egui::Panel::top("strip")
            .frame(egui::Frame::new().fill(BG()).inner_margin(egui::Margin::symmetric(18, 4)).stroke(Stroke::new(1.0_f32, PLATE())))
            .show_inside(ui, |ui| self.ui_strip(ui));
        }
        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(PANEL()).inner_margin(egui::Margin::symmetric(18, 3)))
            .show_inside(ui, |ui| self.ui_status(ui));
        if !mixer {
        egui::Panel::bottom("deck")
            .frame(egui::Frame::new().fill(BG()).inner_margin(egui::Margin::symmetric(18, 10)).stroke(Stroke::new(1.0_f32, PLATE())))
            .show_inside(ui, |ui| self.ui_deck(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG()).inner_margin(egui::Margin::symmetric(18, 12)))
            .show_inside(ui, |ui| {
                self.ui_error_banner(ui);
                if self.show_tuner && !mixer {
                    self.ui_tuner(ui);
                }
                // Daqui para baixo a página rola: a pedaleira nunca fica sem acesso.
                ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                let mut area = egui::ScrollArea::vertical().id_salt("pagina").auto_shrink([false, false]);
                if std::mem::take(&mut self.scroll_top) {
                    area = area.vertical_scroll_offset(0.0);
                }
                area.show(ui, |ui| {
                if mixer {
                    self.ui_mixer(ui);
                    widgets::page_wheel(ui);
                    return;
                }
                if self.layers.show {
                    self.ui_layers(ui);
                }
                if self.studio.show && self.instrument == Instrument::Voz {
                    self.ui_studio(ui);
                }
                if self.hiss.show && self.viewing_main() {
                    self.ui_hiss(ui);
                }
                if self.instrument == Instrument::Bateria {
                    self.ui_drums(ui);
                } else {
                    self.ui_board(ui);
                    self.ui_inspector(ui);
                }
                widgets::page_wheel(ui);
                });
            });
        self.ui_settings(&ctx);
        self.ui_editor(&ctx);
        self.ui_diag_window(&ctx);
        self.ui_update_prompt(&ctx);
        self.handle_files(&ctx);
        self.sync_send();
        self.sync_apps();
        self.sync_layer_levels();
        crate::platform::soft_keyboard(ctx.egui_wants_keyboard_input());
        if self.hiss_listening() {
            ctx.request_repaint();
        }
        self.ui_toasts(&ctx);
        self.update_title(&ctx);
        ctx.request_repaint_after(Duration::from_millis(33));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session();
        self.close_mixer();
        let _ = self.settings.save();
        self.stop();
        // Espera as gravações terminarem de salvar (e converter), até 60 s.
        let t0 = Instant::now();
        while self.finishing.iter().any(|r| r.busy()) && t0.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(50));
        }
        if self.restart_requested {
            // O caminho do executável agora aponta para a versão nova.
            if let Ok(exe) = std::env::current_exe() {
                if let Err(e) = std::process::Command::new(exe).args(std::env::args().skip(1)).spawn() {
                    eprintln!("não consegui reabrir o Corrosion: {e}");
                }
            }
        }
    }
}
