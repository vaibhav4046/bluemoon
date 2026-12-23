//! Spanish instant command grammar (no model, no network).
//!
//! Mirrors Freefall's Spanish shortcuts and extends them with common
//! navigation, scrolling, editing, and volume controls.

use crate::instant::{InstantCtx, InstantState};

fn normalize_es(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .replace('á', "a")
        .replace('é', "e")
        .replace('í', "i")
        .replace('ó', "o")
        .replace('ú', "u")
        .replace('ñ', "n")
        .trim_end_matches(['.', '!', '?'])
        .trim()
        .to_string()
}

fn mod_key(ctx: &InstantCtx) -> &'static str {
    if ctx.platform == "macos" {
        "cmd"
    } else {
        "control"
    }
}

/// Match a Spanish phrase into deterministic DSL lines.
pub fn match_es(text: &str, ctx: &InstantCtx, _state: &mut InstantState) -> Option<Vec<String>> {
    let t = normalize_es(text);
    if t.is_empty() || t.len() > 200 {
        return None;
    }
    let m = mod_key(ctx);
    let line = match t.as_str() {
        "buscar en esta pagina" | "buscar" => format!("press {m}+f"),
        "atras" | "ir atras" | "volver" => {
            if ctx.platform == "macos" {
                "press cmd+[".into()
            } else {
                "press alt+left".into()
            }
        }
        "adelante" | "ir adelante" => {
            if ctx.platform == "macos" {
                "press cmd+]".into()
            } else {
                "press alt+right".into()
            }
        }
        "recargar" | "actualizar" => format!("press {m}+r"),
        "nueva pestana" => format!("press {m}+t"),
        "cerrar pestana" => format!("press {m}+w"),
        "siguiente pestana" | "proxima pestana" => "press control+tab".into(),
        "pestana anterior" => "press control+shift+tab".into(),
        "deshacer" => format!("press {m}+z"),
        "rehacer" => format!("press {m}+y"),
        "copiar" => format!("press {m}+c"),
        "pegar" => format!("press {m}+v"),
        "cortar" => format!("press {m}+x"),
        "silenciar" | "mute" => "press vol_mute".into(),
        "subir volumen" | "mas volumen" => "press vol_up".into(),
        "bajar volumen" | "menos volumen" => "press vol_down".into(),
        "desplaza abajo" | "baja" | "bajar" => {
            let (x, y) = ctx.pointer.or_else(|| {
                ctx.frame
                    .map(|(w, h)| (f64::from(w) / 2.0, f64::from(h) / 2.0))
            })?;
            format!("scroll {x:.0} {y:.0} 0 -360")
        }
        "desplaza arriba" | "sube" | "subir" => {
            let (x, y) = ctx.pointer.or_else(|| {
                ctx.frame
                    .map(|(w, h)| (f64::from(w) / 2.0, f64::from(h) / 2.0))
            })?;
            format!("scroll {x:.0} {y:.0} 0 360")
        }
        "acercar" | "mas zoom" => format!("press {m}+="),
        "alejar" | "menos zoom" => format!("press {m}+-"),
        _ => return None,
    };
    Some(vec![line])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> InstantCtx {
        InstantCtx {
            frame: Some((1280, 720)),
            pointer: Some((640.0, 360.0)),
            platform: "windows",
        }
    }

    #[test]
    fn matches_spanish_navigation_and_editing() {
        let mut st = InstantState::default();
        assert_eq!(
            match_es("Buscar en esta página", &ctx(), &mut st).unwrap(),
            vec!["press control+f"]
        );
        assert_eq!(
            match_es("nueva pestaña", &ctx(), &mut st).unwrap(),
            vec!["press control+t"]
        );
        assert_eq!(
            match_es("deshacer", &ctx(), &mut st).unwrap(),
            vec!["press control+z"]
        );
        assert_eq!(
            match_es("atrás", &ctx(), &mut st).unwrap(),
            vec!["press alt+left"]
        );
        assert_eq!(
            match_es("desplaza abajo", &ctx(), &mut st).unwrap(),
            vec!["scroll 640 360 0 -360"]
        );
        assert_eq!(match_es("hola como estas", &ctx(), &mut st), None);
    }
}
