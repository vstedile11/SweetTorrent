//! Idioma para o que é desenhado fora do React: bandeja do sistema e
//! notificações nativas. A interface manda o locale ao abrir e a cada troca,
//! então o backend nunca precisa adivinhar.

use std::sync::{LazyLock, RwLock};

static LOCALE: LazyLock<RwLock<String>> = LazyLock::new(|| RwLock::new("en".to_string()));

pub fn set(locale: &str) {
    let normalized = if locale.starts_with("pt") {
        "pt-BR"
    } else {
        "en"
    };
    if let Ok(mut current) = LOCALE.write() {
        if current.as_str() != normalized {
            *current = normalized.to_string();
        }
    }
}

pub fn is_pt() -> bool {
    LOCALE
        .read()
        .map(|value| value.as_str() == "pt-BR")
        .unwrap_or(false)
}

pub fn tr(en: &'static str, pt: &'static str) -> &'static str {
    if is_pt() {
        pt
    } else {
        en
    }
}

/// Escolhe o template pelo idioma e formata. É o `tr` das mensagens que
/// carregam dados no meio (caminho, porta, erro original), onde a string
/// estática não alcança. Os dois lados usam os mesmos marcadores.
#[macro_export]
macro_rules! trf {
    ($en:literal, $pt:literal $(,)?) => {
        if $crate::locale::is_pt() {
            ::std::format!($pt)
        } else {
            ::std::format!($en)
        }
    };
    ($en:literal, $pt:literal, $($args:tt)+) => {
        if $crate::locale::is_pt() {
            ::std::format!($pt, $($args)+)
        } else {
            ::std::format!($en, $($args)+)
        }
    };
}

/// Um decimal com a vírgula do português (1,2) ou o ponto do inglês (1.2).
pub fn decimal(value: f64) -> String {
    let text = format!("{value:.1}");
    if is_pt() {
        text.replace('.', ",")
    } else {
        text
    }
}
