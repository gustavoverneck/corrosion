//! Idioma da interface. O texto original é o português; `tr` devolve a
//! tradução quando o idioma escolhido é outro (ou o original, se faltar).

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Lang {
    #[default]
    Pt,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Pt, Lang::En];
    /// Nome no próprio idioma (não se traduz).
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Pt => "Português",
            Lang::En => "English",
        }
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(l: Lang) {
    LANG.store(l as u8, Ordering::Relaxed);
}

pub fn lang() -> Lang {
    if LANG.load(Ordering::Relaxed) == 1 {
        Lang::En
    } else {
        Lang::Pt
    }
}

/// Traduz um texto fixo da interface.
pub fn tr(s: &str) -> &str {
    if lang() == Lang::Pt {
        return s;
    }
    crate::i18n_en::en(s).unwrap_or(s)
}

/// Traduz o nome de uma peça de bateria. Em português "Caixa" e "Tom" também
/// são a caixa do amplificador e o tom da música; aqui são caixa e tom da bateria.
pub fn tr_drum(s: &str) -> &str {
    if lang() == Lang::Pt {
        return s;
    }
    crate::i18n_en::en_drum(s).or_else(|| crate::i18n_en::en(s)).unwrap_or(s)
}

/// Traduz um modelo com `{}` e preenche na ordem: `trf("{} camadas", &[n])`.
pub fn trf(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    let t = tr(template);
    let mut out = String::with_capacity(t.len() + 16);
    let mut it = args.iter();
    let mut rest = t;
    while let Some(i) = rest.find("{}") {
        out.push_str(&rest[..i]);
        match it.next() {
            Some(a) => out.push_str(&a.to_string()),
            None => out.push_str("{}"),
        }
        rest = &rest[i + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Todo texto passado a `tr`/`trf` no código, e todo nome de efeito,
    /// parâmetro e opção, precisa ter tradução.
    #[test]
    fn every_ui_text_has_an_english_version() {
        let mut missing = Vec::new();
        let mut check = |s: &str| {
            if crate::i18n_en::en(s).is_none() && !missing.contains(&s.to_string()) {
                missing.push(s.to_string());
            }
        };
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        let mut stack = vec![src_dir];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") && !p.ends_with("i18n_en.rs") && !p.ends_with("i18n.rs") {
                    files.push(p);
                }
            }
        }
        for f in files {
            let txt = std::fs::read_to_string(&f).unwrap();
            for pat in ["tr(\"", "trf(\"", "row(ui, \"", "section(ui, \"", "caption(ui, \"", "card(ui, \""] {
                let mut rest = txt.as_str();
                while let Some(i) = rest.find(pat) {
                    // ignora identificadores que só terminam em "tr" (ex.: "attr(")
                    let ok = i == 0 || !rest.as_bytes()[i - 1].is_ascii_alphanumeric() && rest.as_bytes()[i - 1] != b'_';
                    rest = &rest[i + pat.len()..];
                    let mut lit = String::new();
                    let mut chars = rest.chars();
                    while let Some(c) = chars.next() {
                        match c {
                            '\\' => {
                                if let Some(n) = chars.next() {
                                    lit.push(match n {
                                        'n' => '\n',
                                        other => other,
                                    });
                                }
                            }
                            '"' => break,
                            c => lit.push(c),
                        }
                    }
                    if ok && !lit.is_empty() {
                        check(&lit);
                    }
                    // row(ui, "rótulo", "ajuda"): a ajuda também é traduzida.
                    if pat.starts_with("row(") {
                        let after = chars.as_str().trim_start();
                        if let Some(rest2) = after.strip_prefix(", \"") {
                            if let Some(end) = rest2.find('"') {
                                let help = &rest2[..end];
                                if !help.is_empty() {
                                    check(help);
                                }
                            }
                        }
                    }
                }
            }
        }
        use crate::dsp::effects::BuiltinKind;
        use crate::params::ParamKind;
        for k in BuiltinKind::ALL {
            check(k.label());
            for d in k.defs() {
                check(d.name);
                if let ParamKind::Choice(opts) = d.kind {
                    for o in opts {
                        check(o);
                    }
                }
            }
        }
        for i in crate::chain::Instrument::ALL {
            check(i.label());
        }
        for k in crate::drums::KITS {
            check(k);
        }
        for p in crate::rhythm::builtin_patterns() {
            check(p.name);
        }
        for n in crate::rhythm::INST_NAMES {
            assert!(crate::i18n_en::en_drum(n).or_else(|| crate::i18n_en::en(n)).is_some(), "peça sem tradução: {n}");
        }
        for f in crate::recorder::Format::ALL {
            check(f.hint());
        }
        for b in crate::recorder::WavBits::ALL {
            check(b.label());
        }
        // Rótulos de chaves (widgets::toggle) e listas fixas da interface.
        for f in [include_str!("gui/deck.rs"), include_str!("gui/board.rs"), include_str!("gui/settings_ui.rs")] {
            let mut rest = f;
            while let Some(i) = rest.find("toggle(ui, &mut ") {
                rest = &rest[i + 16..];
                let line_end = rest.find('\n').unwrap_or(rest.len());
                let line = &rest[..line_end];
                if let Some(q) = line.find(", \"") {
                    let lit = &line[q + 3..];
                    if let Some(e) = lit.find('"') {
                        if e > 0 {
                            check(&lit[..e]);
                        }
                    }
                }
            }
        }
        for (_, a, b) in crate::gui::settings_ui::PAGES {
            check(a);
            check(b);
        }
        for (a, b) in crate::gui::settings_ui::SHORTCUTS {
            check(a);
            check(b);
        }
        for c in crate::gui::settings_ui::CREDITS {
            check(c);
        }
        for p in crate::drumkit::PIECES {
            assert!(crate::i18n_en::en_drum(p.name).or_else(|| crate::i18n_en::en(p.name)).is_some(), "peça sem tradução: {}", p.name);
        }
        for extra in ["Bateria eletrônica / MIDI", "Bateria microfonada", "Peças", "Microfones", "Efeitos da mixagem", "Leve", "Firme", "Gate", "Equalizador", "Compressor", "Pan", "Afinação", "Estéreo", "Mono", "4 (semicolcheias)", "3 (tercinas)", "de concerto (Dó)", "escrita para sax em Sib (soprano, tenor)", "escrita para sax em Mib (alto, barítono)", "Ligado", "Desligado", "normal", "acento", "fantasma (bem fraco)"] {
            check(extra);
        }
        assert!(missing.is_empty(), "{} textos sem tradução:\n{}", missing.len(), missing.join("\n"));
    }

    #[test]
    fn fills_templates_in_order() {
        set_lang(Lang::Pt);
        assert_eq!(trf("{} de {}", &[&1, &"dois"]), "1 de dois");
    }
}
