//! Os outros programas do computador, para o mixer.
//!
//! - **O que você ouve** é o volume que o próprio Windows guarda para cada
//!   programa (o do mixer dele). Nada é capturado nem tocado de novo: não há
//!   som dobrado nem atraso.
//! - **O que vai para a transmissão** é uma captura separada de cada programa
//!   escolhido (Windows 10 2004 ou mais novo). Ela vem depois do volume acima,
//!   então o ganho é compensado: abaixar o Discord no fone não o abaixa na live.

use crate::engine::AtomicF32Default;
use rtrb::{Consumer, Producer};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Taxa em que os programas são capturados.
pub const APP_SR: u32 = 48_000;
/// Volume de quem está calado só para o usuário: -60 dB. Zero (ou o mudo do
/// Windows) calaria a captura também.
pub const HUSH: f32 = 0.001;

/// Um programa com som aberto.
#[derive(Clone, Debug, PartialEq)]
pub struct AppInfo {
    /// Nome do executável em minúsculas: é a chave nas configurações.
    pub key: String,
    pub name: String,
    /// Volume no Windows, de 0 a 1.
    pub volume: f32,
    pub muted: bool,
    /// Sons do sistema: dá para mudar o volume, não para capturar.
    pub system: bool,
    pub peak: f32,
    /// Captura falhou.
    pub error: Option<String>,
    /// Outro programa que vai junto na captura deste (foi aberto por ele).
    pub brings: Option<String>,
}

/// Som de um programa a caminho da transmissão (estéreo, `APP_SR`).
pub struct Feed {
    pub queue: Consumer<f32>,
    pub ctl: Arc<FeedCtl>,
}

#[derive(Default)]
pub struct FeedCtl {
    pub gain_db: AtomicF32Default,
    pub peak: AtomicF32Default,
}

pub(crate) enum Cmd {
    Volume(String, f32),
    Mute(String, bool),
}

#[derive(Default)]
struct Shared {
    apps: Vec<AppInfo>,
    cmds: Vec<Cmd>,
    /// Programas a capturar.
    want: BTreeMap<String, Arc<FeedCtl>>,
    /// Transmissão aberta: por onde entregar as capturas e em que dispositivo
    /// ela toca (quem já toca nele não é capturado, para não dobrar).
    sink: Option<Producer<Feed>>,
    sink_device: Option<String>,
    sink_epoch: u64,
    quit: bool,
}

/// Conversa com a thread que cuida dos programas.
pub struct Hub {
    shared: Arc<Mutex<Shared>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Hub {
    pub fn start() -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("programas".into()).spawn(move || sys::run(s)).ok();
        Self { shared, thread }
    }

    pub fn apps(&self) -> Vec<AppInfo> {
        self.shared.lock().map(|s| s.apps.clone()).unwrap_or_default()
    }

    pub fn set_volume(&self, key: &str, v: f32) {
        self.push(Cmd::Volume(key.into(), v.clamp(0.0, 1.0)));
    }

    pub fn set_mute(&self, key: &str, on: bool) {
        self.push(Cmd::Mute(key.into(), on));
    }

    fn push(&self, c: Cmd) {
        if let Ok(mut s) = self.shared.lock() {
            // A interface já mostra o novo valor, sem esperar a thread.
            for a in s.apps.iter_mut() {
                match &c {
                    Cmd::Volume(k, v) if *k == a.key => a.volume = *v,
                    Cmd::Mute(k, m) if *k == a.key => a.muted = *m,
                    _ => {}
                }
            }
            // Arrastar um controle gera muitos pedidos: só o último importa.
            s.cmds.retain(|o| !matches!((o, &c), (Cmd::Volume(a, _), Cmd::Volume(b, _)) | (Cmd::Mute(a, _), Cmd::Mute(b, _)) if a == b));
            s.cmds.push(c);
        }
    }

    pub fn set_sink(&self, sink: Option<(Producer<Feed>, String)>) {
        if let Ok(mut s) = self.shared.lock() {
            let (p, d) = sink.map_or((None, None), |(p, d)| (Some(p), Some(d)));
            s.sink = p;
            s.sink_device = d;
            s.sink_epoch += 1;
        }
    }

    pub fn set_want(&self, want: BTreeMap<String, Arc<FeedCtl>>) {
        if let Ok(mut s) = self.shared.lock() {
            s.want = want;
        }
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        if let Ok(mut s) = self.shared.lock() {
            s.quit = true;
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Nome para mostrar a partir do executável.
#[cfg(any(windows, test))]
fn pretty(exe: &str) -> String {
    let stem = exe.strip_suffix(".exe").unwrap_or(exe);
    let known = [
        ("chrome", "Google Chrome"),
        ("msedge", "Microsoft Edge"),
        ("firefox", "Firefox"),
        ("brave", "Brave"),
        ("opera", "Opera"),
        ("vlc", "VLC"),
        ("obs64", "OBS Studio"),
        ("steamwebhelper", "Steam"),
        ("ms-teams", "Microsoft Teams"),
        ("applemusic", "Apple Music"),
    ];
    if let Some((_, n)) = known.iter().find(|(k, _)| *k == stem) {
        return n.to_string();
    }
    let mut c = stem.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// Ganho que desfaz o volume do Windows na captura.
#[cfg(any(windows, test))]
fn undo(volume: f32) -> f32 {
    // Abaixo de -66 dB quase não sobra som: não vale amplificar.
    if volume < 0.0005 { 0.0 } else { 1.0 / volume }
}

/// `pid` descende de `of`?
#[cfg(any(windows, test))]
fn descends(pid: u32, of: u32, parent: &std::collections::HashMap<u32, u32>) -> bool {
    let mut p = pid;
    // Limite: o Windows reaproveita números e pode formar um círculo.
    for _ in 0..32 {
        match parent.get(&p) {
            Some(&q) if q == of => return true,
            Some(&q) if q != 0 && q != p => p = q,
            _ => return false,
        }
    }
    false
}

#[cfg(windows)]
mod sys {
    use super::*;
    use rtrb::RingBuffer;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    use windows::core::{Interface, GUID, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, S_OK};
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION};

    struct Session {
        key: String,
        pid: u32,
        system: bool,
        /// Toca no dispositivo da transmissão: já está nela.
        on_sink: bool,
        vol: ISimpleAudioVolume,
        meter: Option<IAudioMeterInformation>,
    }

    struct Capture {
        key: String,
        /// Ganho pedido à thread de captura (desfaz o volume do Windows).
        gain: Arc<AtomicF32Default>,
        stop: Arc<AtomicBool>,
        error: Arc<Mutex<Option<String>>>,
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn run(shared: Arc<Mutex<Shared>>) {
        let _ = wasapi::initialize_mta();
        let mut sessions: Vec<Session> = Vec::new();
        let mut caps: HashMap<u32, Capture> = HashMap::new();
        let mut names: HashMap<u32, String> = HashMap::new();
        let mut brings: HashMap<String, String> = HashMap::new();
        let (mut epoch, mut listed) = (0, None::<Instant>);
        loop {
            let (cmds, want, sink_device, now_epoch, quit) = {
                let Ok(mut s) = shared.lock() else { return };
                (std::mem::take(&mut s.cmds), s.want.clone(), s.sink_device.clone(), s.sink_epoch, s.quit)
            };
            for c in &cmds {
                apply(c, &sessions, &caps);
            }
            if quit {
                return;
            }
            if now_epoch != epoch {
                epoch = now_epoch;
                caps.clear();
                listed = None;
            }
            if listed.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
                listed = Some(Instant::now());
                if let Ok(s) = list(sink_device.as_deref(), &mut names) {
                    sessions = s;
                }
                brings.clear();
                let live = sink_device.is_some();
                let mut pids: Vec<(u32, &str)> = sessions.iter().filter(|s| live && !s.system && !s.on_sink && want.contains_key(&s.key)).map(|s| (s.pid, &s.key[..])).collect();
                pids.sort();
                pids.dedup();
                if !pids.is_empty() {
                    let parent = parents();
                    // Quem descende de outro escolhido já vem na captura dele.
                    let all = pids.clone();
                    pids.retain(|(p, _)| !all.iter().any(|(q, _)| q != p && descends(*p, *q, &parent)));
                    for (p, key) in &pids {
                        if let Some(o) = sessions.iter().find(|o| o.key != *key && !o.system && !want.contains_key(&o.key) && descends(o.pid, *p, &parent)) {
                            brings.insert(key.to_string(), pretty(&o.key));
                        }
                    }
                }
                caps.retain(|p, _| pids.iter().any(|(q, _)| q == p));
                for (pid, key) in pids {
                    if caps.contains_key(&pid) {
                        continue;
                    }
                    let (prod, queue) = RingBuffer::<f32>::new(crate::broadcast::RING);
                    let ctl = want[key].clone();
                    let sent = shared.lock().ok().is_some_and(|mut s| s.sink_epoch == epoch && s.sink.as_mut().is_some_and(|k| k.push(Feed { queue, ctl: ctl.clone() }).is_ok()));
                    if sent {
                        caps.insert(pid, capture(pid, key, prod, ctl));
                    }
                }
            }

            // Medidores, volumes e a compensação, umas 25 vezes por segundo.
            let mut apps: BTreeMap<String, AppInfo> = BTreeMap::new();
            for s in &sessions {
                let (v, m, p) = unsafe {
                    (
                        s.vol.GetMasterVolume().unwrap_or(1.0),
                        s.vol.GetMute().map(|b| b.as_bool()).unwrap_or(false),
                        s.meter.as_ref().and_then(|m| m.GetPeakValue().ok()).unwrap_or(0.0),
                    )
                };
                if let Some(c) = caps.get(&s.pid) {
                    c.gain.set(undo(v));
                }
                let a = apps.entry(s.key.clone()).or_insert_with(|| AppInfo {
                    key: s.key.clone(),
                    name: if s.system { String::new() } else { pretty(&s.key) },
                    volume: v,
                    muted: m,
                    system: s.system,
                    peak: 0.0,
                    error: caps.values().filter(|c| c.key == s.key).find_map(|c| c.error.lock().ok()?.clone()),
                    brings: brings.get(&s.key).cloned(),
                });
                a.peak = a.peak.max(p);
            }
            if let Ok(mut s) = shared.lock() {
                // Pedidos que chegaram agora ainda não estão nestes números.
                if s.cmds.is_empty() {
                    s.apps = apps.into_values().collect();
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    fn apply(c: &Cmd, sessions: &[Session], caps: &HashMap<u32, Capture>) {
        let none: *const GUID = std::ptr::null();
        match c {
            Cmd::Volume(key, v) => {
                let hit: Vec<&Session> = sessions.iter().filter(|s| s.key == *key).collect();
                let old = hit.first().and_then(|s| unsafe { s.vol.GetMasterVolume().ok() }).unwrap_or(1.0);
                let gains: Vec<&Capture> = hit.iter().filter_map(|s| caps.get(&s.pid)).collect();
                let ratio = (v.max(1e-4) / old.max(1e-4)).max(old.max(1e-4) / v.max(1e-4));
                // Mudança grande numa captura no ar: a compensação e o som novo
                // não chegam no mesmo instante, e por alguns ms sairia alto
                // demais. Fecha a captura, troca e abre de novo.
                let gate = !gains.is_empty() && ratio > 1.5;
                if gate {
                    gains.iter().for_each(|c| c.gain.set(0.0));
                    std::thread::sleep(Duration::from_millis(40));
                }
                for s in &hit {
                    let _ = unsafe { s.vol.SetMasterVolume(*v, none) };
                }
                if gate {
                    std::thread::sleep(Duration::from_millis(60));
                }
                gains.iter().for_each(|c| c.gain.set(undo(*v)));
            }
            Cmd::Mute(key, on) => {
                for s in sessions.iter().filter(|s| s.key == *key) {
                    let _ = unsafe { s.vol.SetMute(*on, none) };
                }
            }
        }
    }

    /// Sessões de áudio de todas as saídas, menos as do próprio Corrosion.
    fn list(sink: Option<&str>, names: &mut HashMap<u32, String>) -> windows::core::Result<Vec<Session>> {
        let sink_id = sink.and_then(|name| {
            let e = wasapi::DeviceEnumerator::new().ok()?;
            let c = e.get_device_collection(wasapi::Direction::Render).ok()?;
            let found = (&c).into_iter().flatten().find(|d| d.get_friendlyname().is_ok_and(|n| n == name));
            found?.get_id().ok()
        });
        let me = std::process::id();
        let mut out = Vec::new();
        let mut seen = HashMap::new();
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let devs = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..devs.GetCount()? {
                let Ok(d) = devs.Item(i) else { continue };
                let id = d.GetId().ok().map(|p| {
                    let s = p.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(p.0 as _));
                    s
                });
                let on_sink = sink_id.is_some() && id == sink_id;
                let Ok(man) = d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let Ok(list) = man.GetSessionEnumerator() else { continue };
                for k in 0..list.GetCount().unwrap_or(0) {
                    let Ok(c) = list.GetSession(k) else { continue };
                    if c.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
                        continue;
                    }
                    let (Ok(c2), Ok(vol)) = (c.cast::<IAudioSessionControl2>(), c.cast::<ISimpleAudioVolume>()) else { continue };
                    let system = c2.IsSystemSoundsSession() == S_OK;
                    let pid = c2.GetProcessId().unwrap_or(0);
                    if pid == me || (pid == 0 && !system) {
                        continue;
                    }
                    let key = if system { "sistema".to_string() } else { names.get(&pid).cloned().or_else(|| exe_of(pid)).unwrap_or_default() };
                    if key.is_empty() {
                        continue;
                    }
                    seen.insert(pid, key.clone());
                    out.push(Session { key, pid, system, on_sink, vol, meter: c.cast().ok() });
                }
            }
        }
        // Só quem ainda existe: o Windows reaproveita os números de processo.
        *names = seen;
        Ok(out)
    }

    fn exe_of(pid: u32) -> Option<String> {
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 1024];
            let mut n = buf.len() as u32;
            let r = QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut n);
            let _ = CloseHandle(h);
            r.ok()?;
            let path = String::from_utf16_lossy(&buf[..n as usize]);
            Some(path.rsplit('\\').next()?.to_lowercase())
        }
    }

    fn parents() -> HashMap<u32, u32> {
        let mut m = HashMap::new();
        unsafe {
            let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return m };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(h, &mut e).is_ok();
            while ok {
                m.insert(e.th32ProcessID, e.th32ParentProcessID);
                ok = Process32NextW(h, &mut e).is_ok();
            }
            let _ = CloseHandle(h);
        }
        m
    }

    fn capture(pid: u32, key: &str, prod: Producer<f32>, ctl: Arc<FeedCtl>) -> Capture {
        let c = Capture { key: key.into(), gain: Default::default(), stop: Default::default(), error: Default::default() };
        let (gain, stop, error) = (c.gain.clone(), c.stop.clone(), c.error.clone());
        let _ = std::thread::Builder::new().name("captura".into()).spawn(move || {
            if let Err(e) = capture_loop(pid, prod, &ctl, &gain, &stop) {
                eprintln!("captura do processo {pid}: {e}");
                if let Ok(mut s) = error.lock() {
                    *s = Some(e.to_string());
                }
            }
        });
        c
    }

    fn capture_loop(pid: u32, mut prod: Producer<f32>, ctl: &FeedCtl, gain: &AtomicF32Default, stop: &AtomicBool) -> Result<(), wasapi::WasapiError> {
        use wasapi::*;
        let _ = initialize_mta();
        let fmt = WaveFormat::new(32, 32, SampleType::Float, APP_SR as usize, 2, None);
        let mut client = AudioClient::new_application_loopback_client(pid, true)?;
        client.initialize_client(&fmt, Direction::Capture, StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 }, None)?;
        let ev = client.set_get_eventhandle()?;
        let cap = client.get_audiocaptureclient()?;
        let mut q = std::collections::VecDeque::<u8>::with_capacity(1 << 17);
        client.start_stream()?;
        let mut g = 0.0f32;
        while !stop.load(Ordering::Relaxed) && !prod.is_abandoned() {
            // Sem som, o evento pode não vir: não é erro.
            if ev.wait_for_event(100).is_err() {
                continue;
            }
            while cap.get_next_packet_size()?.unwrap_or(0) > 0 {
                cap.read_from_device_to_deque(&mut q)?;
            }
            let want = gain.get();
            let mut peak = 0.0f32;
            let n = (q.len() / 8).min(prod.slots() / 2);
            for _ in 0..n {
                // Descer é rápido, subir é mais lento (~10 ms).
                g += (want - g) * if want < g { 0.02 } else { 0.004 };
                for _ in 0..2 {
                    let b = [0; 4].map(|_: u8| q.pop_front().unwrap_or(0));
                    let v = (f32::from_le_bytes(b) * g).clamp(-1.0, 1.0);
                    peak = peak.max(v.abs());
                    let _ = prod.push(v);
                }
            }
            q.clear();
            ctl.peak.set(ctl.peak.get().max(peak));
        }
        let _ = client.stop_stream();
        Ok(())
    }
}

#[cfg(not(windows))]
mod sys {
    use super::*;

    /// Só o Windows oferece isto. Para ver a tela fora dele, uma lista de
    /// mentira: `CORROSION_PROGRAMAS=spotify.exe,discord.exe`.
    pub fn run(shared: Arc<Mutex<Shared>>) {
        let Ok(list) = std::env::var("CORROSION_PROGRAMAS") else { return };
        if let Ok(mut s) = shared.lock() {
            s.apps = list
                .split(',')
                .enumerate()
                .map(|(i, k)| AppInfo { key: k.into(), name: k.trim_end_matches(".exe").into(), volume: 1.0 - 0.2 * i as f32, muted: false, system: k == "sistema", peak: 0.3, error: None, brings: None })
                .collect();
        }
        loop {
            std::thread::sleep(std::time::Duration::from_millis(40));
            let Ok(mut s) = shared.lock() else { return };
            s.cmds.clear();
            let _ = (&s.want, &s.sink, &s.sink_device, s.sink_epoch);
            if s.quit {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nomes_e_compensacao() {
        assert_eq!(pretty("spotify.exe"), "Spotify");
        assert_eq!(pretty("chrome.exe"), "Google Chrome");
        assert_eq!(undo(0.25), 4.0);
        assert!((undo(HUSH) * HUSH - 1.0).abs() < 1e-6);
        assert_eq!(undo(0.0), 0.0);
    }

    #[test]
    fn parentesco_de_processos() {
        // 10 → 20 → 30; 40 e 41 em círculo.
        let m = [(20, 10), (30, 20), (40, 41), (41, 40)].into_iter().collect();
        assert!(descends(30, 10, &m) && descends(20, 10, &m));
        assert!(!descends(10, 30, &m) && !descends(30, 30, &m) && !descends(40, 10, &m));
    }

    /// Processo filho do teste abaixo: toca um tom por 14 s.
    #[test]
    #[ignore]
    fn toca_um_tom() {
        use cpal::traits::*;
        let d = cpal::default_host().default_output_device().expect("sem saída");
        let c = d.default_output_config().unwrap();
        let (sr, ch, mut i) = (c.sample_rate() as f32, c.channels() as usize, 0u64);
        let st = d
            .build_output_stream::<f32, _, _>(
                c.config(),
                move |b: &mut [f32], _| {
                    for f in b.chunks_mut(ch) {
                        f.fill(0.2 * (std::f32::consts::TAU * 440.0 * i as f32 / sr).sin());
                        i = (i + 1) % (sr as u64 * 10);
                    }
                },
                |e| panic!("{e}"),
                None,
            )
            .unwrap();
        st.play().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(14));
    }

    /// Precisa de Windows com placa de som (o CI instala uma virtual). Outro
    /// processo toca um tom; o volume dele no Windows muda e o nível na
    /// transmissão tem de continuar o mesmo.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn volume_no_fone_nao_muda_a_transmissao() {
        use std::time::Duration;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap()).args(["--ignored", "--exact", "apps::tests::toca_um_tom"]).spawn().unwrap();
        let hub = Hub::start();
        std::thread::sleep(Duration::from_secs(2));
        let apps = hub.apps();
        println!("programas: {apps:?}");
        let key = apps.iter().find(|a| a.key.starts_with("corrosion")).expect("o processo filho não apareceu").key.clone();
        hub.set_volume(&key, 1.0);
        let ctl = Arc::new(FeedCtl::default());
        let (sink, mut feeds) = rtrb::RingBuffer::new(8);
        hub.set_sink(Some((sink, "nenhum".into())));
        hub.set_want([(key.clone(), ctl)].into_iter().collect());
        std::thread::sleep(Duration::from_millis(1500));
        let mut feed = feeds.pop().expect("a captura não começou");
        let mut level = |what: &str| {
            while feed.queue.pop().is_ok() {}
            std::thread::sleep(Duration::from_millis(400));
            let mut v = Vec::new();
            while let Ok(x) = feed.queue.pop() {
                v.push(x);
            }
            let rms = (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt();
            println!("{what}: {} amostras, nível {rms:.4}, erro {:?}", v.len(), hub.apps().iter().find_map(|a| a.error.clone()));
            rms
        };
        let full = level("volume 100%");
        hub.set_volume(&key, 0.25);
        std::thread::sleep(Duration::from_millis(700));
        let quarter = level("volume 25%");
        hub.set_volume(&key, HUSH);
        std::thread::sleep(Duration::from_millis(700));
        let hush = level("calado no fone");
        hub.set_volume(&key, 1.0);
        std::thread::sleep(Duration::from_millis(300));
        let _ = child.kill();
        assert!((full - 0.1414).abs() < 0.02, "nível {full}");
        assert!((quarter / full - 1.0).abs() < 0.1, "25%: {quarter} contra {full}");
        assert!((hush / full - 1.0).abs() < 0.15, "calado: {hush} contra {full}");
    }
}
