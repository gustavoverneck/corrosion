//! Avisos de atualização. Tudo passa por uma pergunta ao usuário: atualizar
//! (baixar e instalar) e depois reiniciar.

use super::App;
use crate::i18n::{tr, trf};
use crate::theme::*;
use crate::updater::{State, RELEASES_PAGE};
use eframe::egui::{self, vec2, Align, Layout, RichText, Stroke};

impl App {
    /// Chamado a cada quadro: reage às mudanças de estado da verificação.
    pub(crate) fn poll_updates(&mut self) {
        let st = self.updater.state();
        if st == self.update_seen {
            return;
        }
        match &st {
            State::Available(r) => {
                let skipped = self.settings.skip_version.as_deref() == Some(r.version.as_str());
                let manual = std::mem::take(&mut self.update_manual);
                // Pergunta uma vez por versão (ou sempre, se foi o usuário que procurou).
                if manual || !skipped {
                    self.update_prompt = true;
                }
            }
            State::UpToDate { manual: true } => {
                self.notify(trf("Você já está na versão mais recente ({}).", &[&env!("CARGO_PKG_VERSION")]), None);
            }
            State::Failed { msg, manual: true } => {
                self.fail(trf("Não consegui atualizar: {}", &[msg]));
                self.update_prompt = false;
            }
            State::Ready(_) => self.update_prompt = true,
            _ => {}
        }
        self.update_seen = st;
    }

    /// Botão discreto no topo quando há atualização esperando resposta.
    pub(crate) fn ui_update_chip(&mut self, ui: &mut egui::Ui) {
        let (label, tip) = match self.updater.state() {
            State::Available(r) if self.settings.skip_version.as_deref() != Some(r.version.as_str()) => {
                (trf("Versão {} disponível", &[&r.version]), tr("Clique para ver as novidades e atualizar"))
            }
            State::Downloading { done, total, .. } => (trf("Baixando atualização… {}%", &[&(done * 100 / total.max(1))]), ""),
            State::Ready(r) => (trf("Reinicie para usar a {}", &[&r.version]), tr("A atualização já está instalada")),
            _ => return,
        };
        let b = egui::Button::new(RichText::new(label).color(BG())).fill(PATINA()).corner_radius(6).min_size(vec2(0.0, 30.0));
        let r = ui.add(b);
        let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
        if r.clicked() {
            self.update_prompt = true;
        }
    }

    pub(crate) fn ui_update_prompt(&mut self, ctx: &egui::Context) {
        if !self.update_prompt {
            return;
        }
        let st = self.updater.state();
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::new("update")).frame(egui::Frame::new().fill(PANEL()).stroke(Stroke::new(1.0_f32, PLATE_HI())).corner_radius(12).inner_margin(20)).show(ctx, |ui| {
            ui.set_width(520.0);
            match &st {
                State::Available(r) => {
                    ui.label(RichText::new(tr("Nova versão do Corrosion")).font(display(22.0)));
                    ui.label(RichText::new(trf("Você tem a {} e a {} já está disponível. Quer atualizar agora?", &[&env!("CARGO_PKG_VERSION"), &r.version])).color(INK()));
                    ui.add_space(8.0);
                    if !r.notes.trim().is_empty() {
                        egui::Frame::new().fill(WELL()).corner_radius(8).inner_margin(10).show(ui, |ui| {
                            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                                ui.set_width(480.0);
                                ui.label(RichText::new(plain_notes(&r.notes)).small().color(INK_MUTED()));
                            });
                        });
                        ui.add_space(8.0);
                    }
                    match &r.asset {
                        Some(a) => {
                            ui.label(
                                RichText::new(trf(
                                    "O download tem {} MB. As suas pedaleiras, presets e gravações não são mexidos; a versão nova começa a valer quando o Corrosion reiniciar.",
                                    &[&format!("{:.1}", a.size as f32 / 1e6)],
                                ))
                                .small()
                                .color(INK_MUTED()),
                            );
                        }
                        None => {
                            ui.label(RichText::new(tr("Para este sistema não há atualização automática: abra a página e baixe a versão nova.")).small().color(INK_MUTED()));
                        }
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if r.asset.is_some() {
                            if ui.add(egui::Button::new(RichText::new(tr("Atualizar agora")).color(BG())).fill(PATINA())).clicked() {
                                self.updater.install(r.clone());
                            }
                        } else if ui.add(egui::Button::new(RichText::new(tr("Abrir a página de download")).color(BG())).fill(PATINA())).clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(&r.page));
                            close = true;
                        }
                        if ui.button(tr("Agora não")).on_hover_text(tr("Pergunta de novo da próxima vez que o Corrosion abrir")).clicked() {
                            close = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button(tr("Pular esta versão")).on_hover_text(tr("Não avisa mais sobre esta versão")).clicked() {
                                self.settings.skip_version = Some(r.version.clone());
                                close = true;
                            }
                        });
                    });
                }
                State::Downloading { release, done, total } => {
                    ui.label(RichText::new(trf("Atualizando para a {}", &[&release.version])).font(display(22.0)));
                    ui.add_space(6.0);
                    let f = *done as f32 / (*total).max(1) as f32;
                    ui.add(egui::ProgressBar::new(f).fill(dim(PATINA(), 0.8)).text(format!("{:.1} / {:.1} MB", *done as f32 / 1e6, *total as f32 / 1e6)));
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("Pode continuar tocando enquanto baixa.")).small().color(INK_MUTED()));
                    ui.add_space(8.0);
                    if ui.button(tr("Esconder")).clicked() {
                        close = true;
                    }
                }
                State::Ready(r) => {
                    ui.label(RichText::new(tr("Atualização instalada")).font(display(22.0)));
                    ui.label(RichText::new(trf("A versão {} está pronta. Quer reiniciar o Corrosion agora para usá-la?", &[&r.version])).color(INK()));
                    if self.is_recording() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(tr("Há uma gravação em andamento: ela será finalizada e salva antes de reiniciar.")).color(BRASS()));
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("A sessão é guardada e volta como está.")).small().color(INK_MUTED()));
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(RichText::new(tr("Reiniciar agora")).color(BG())).fill(PATINA())).clicked() {
                            self.restart_requested = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            close = true;
                        }
                        if ui.button(tr("Depois")).on_hover_text(tr("A versão nova começa a valer na próxima vez que você abrir o Corrosion")).clicked() {
                            close = true;
                        }
                    });
                }
                _ => close = true,
            }
        });
        // Esc ou clique fora fecha, menos durante o download (que segue em segundo plano).
        if close || (modal.should_close() && !matches!(st, State::Downloading { .. })) {
            self.update_prompt = false;
        }
    }

    /// Seção "Atualizações" em Configurações > Sobre.
    pub(crate) fn ui_update_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            crate::widgets::toggle(ui, &mut self.settings.check_updates, "Procurar atualizações ao abrir", PATINA());
        });
        ui.label(RichText::new(tr("Só consulta se há versão nova; baixar e instalar sempre pedem a sua confirmação.")).small().color(INK_MUTED()));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let busy = self.updater.busy();
            if ui.add_enabled(!busy, egui::Button::new(tr("Procurar agora"))).clicked() {
                self.update_manual = true;
                self.updater.check(true);
            }
            let status = match self.updater.state() {
                State::Checking { .. } => tr("Procurando…").to_string(),
                State::UpToDate { .. } => tr("Você está na versão mais recente.").to_string(),
                State::Available(r) => trf("Versão {} disponível.", &[&r.version]),
                State::Downloading { done, total, .. } => trf("Baixando… {}%", &[&(done * 100 / total.max(1))]),
                State::Ready(r) => trf("A {} está instalada; reinicie para usar.", &[&r.version]),
                State::Failed { msg, .. } => trf("Falhou: {}", &[&msg]),
                State::Idle => String::new(),
            };
            ui.label(RichText::new(status).small().color(INK_MUTED()));
            if matches!(self.updater.state(), State::Available(_) | State::Ready(_)) && ui.small_button(tr("Abrir")).clicked() {
                self.update_prompt = true;
            }
        });
        if ui.small_button(tr("Página de releases")).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(RELEASES_PAGE));
        }
        if self.settings.skip_version.is_some() && ui.small_button(tr("Voltar a avisar sobre versões puladas")).clicked() {
            self.settings.skip_version = None;
        }
    }
}

/// Notas da release em texto simples (a fonte não tem todos os símbolos do Markdown).
fn plain_notes(md: &str) -> String {
    md.trim()
        .lines()
        .filter(|l| l.trim() != "---")
        .map(|l| {
            let l = l.replace("**", "").replace('`', "").replace('→', ">");
            match l.strip_prefix("- ") {
                Some(rest) => format!("• {rest}"),
                None => l.trim_start_matches('#').trim_start().to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn notes_lose_markdown() {
        assert_eq!(super::plain_notes("## v1\n- **Novo** `x` → y\n---"), "v1\n• Novo x > y");
    }
}
