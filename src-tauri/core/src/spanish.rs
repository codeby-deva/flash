//! Built-in commands in Spanish. Each one becomes the English command that
//! already exists, so both languages do exactly the same.

use regex::Regex;
use std::sync::OnceLock;

/// Names of apps and folders that Spanish people say differently.
const PLACES: [(&str, &str); 28] = [
    ("calculadora", "calculator"),
    ("notas", "notes"),
    ("mensajes", "messages"),
    ("correo", "mail"),
    ("mail", "mail"),
    ("calendario", "calendar"),
    ("recordatorios", "reminders"),
    ("música", "music"),
    ("musica", "music"),
    ("fotos", "photos"),
    ("mapas", "maps"),
    ("ajustes", "settings"),
    ("ajustes del sistema", "settings"),
    ("terminal", "terminal"),
    ("escritorio", "desktop"),
    ("carpeta escritorio", "desktop folder"),
    ("descargas", "downloads"),
    ("carpeta descargas", "downloads folder"),
    ("carpeta de descargas", "downloads folder"),
    ("documentos", "documents"),
    ("carpeta documentos", "documents folder"),
    ("carpeta de documentos", "documents folder"),
    ("imágenes", "pictures"),
    ("imagenes", "pictures"),
    ("carpeta de imágenes", "pictures folder"),
    ("películas", "videos"),
    ("vídeos", "videos"),
    ("videos", "videos"),
];

const KEYS: [(&str, &str); 24] = [
    ("comando", "command"),
    ("cmd", "command"),
    ("control", "control"),
    ("opción", "option"),
    ("opcion", "option"),
    ("alt", "option"),
    ("mayúsculas", "shift"),
    ("mayusculas", "shift"),
    ("mayús", "shift"),
    ("intro", "enter"),
    ("enter", "enter"),
    ("retorno", "enter"),
    ("escape", "escape"),
    ("esc", "escape"),
    ("tabulador", "tab"),
    ("tab", "tab"),
    ("espacio", "space"),
    ("borrar", "backspace"),
    ("suprimir", "delete"),
    ("arriba", "up"),
    ("abajo", "down"),
    ("izquierda", "left"),
    ("derecha", "right"),
    ("más", "+"),
];

/// Whole commands, without anything to fill in.
const PHRASES: [(&str, &str); 21] = [
    (
        r"(?:baja|desplaza(?:te)?|desplázate)(?: (?:hacia )?abajo)?(?: la página| la pagina)?",
        "scroll down",
    ),
    (r"baja un poco(?: más| mas)?", "scroll down a little"),
    (
        r"(?:sube|desplaza(?:te)? (?:hacia )?arriba|desplázate (?:hacia )?arriba)(?: la página| la pagina)?",
        "scroll up",
    ),
    (r"sube un poco(?: más| mas)?", "scroll up a little"),
    (r"un poco (?:más|mas)", "a little more"),
    (
        r"(?:ve|vete|baja) (?:al final|hasta el final|abajo del todo)",
        "scroll to the bottom",
    ),
    (
        r"(?:ve|vete|sube) (?:al principio|hasta arriba|arriba del todo)",
        "scroll to the top",
    ),
    (r"(?:vuelve|ve) atr[áa]s|atr[áa]s", "go back"),
    (r"ve adelante|adelante", "go forward"),
    (r"(?:abre una )?(?:nueva pestaña|pestaña nueva)", "new tab"),
    (r"(?:siguiente pestaña|pestaña siguiente)", "next tab"),
    (r"pestaña anterior", "previous tab"),
    (r"(?:selecciona|seleccionar) todo", "select all"),
    (
        r"copia (?:la selección|la seleccion|lo seleccionado)",
        "copy selection",
    ),
    (r"(?:acerca|aumenta el zoom|más zoom)", "zoom in"),
    (r"(?:aleja|reduce el zoom|menos zoom)", "zoom out"),
    (r"tamaño real", "actual size"),
    (
        r"(?:haz|toma|saca) una captura(?: de pantalla)?|captura de pantalla",
        "take a screenshot",
    ),
    (r"(?:haz )?doble clic", "double click"),
    (r"(?:haz )?clic derecho", "right click"),
    (r"haz clic|clic", "click"),
];

fn lead() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(r"(?i)^(?:(?:oye|hola|ok|vale),? )?(?:flash,? )?(?:por favor,? )?(?:(?:puedes|podrías|podrias) )?").unwrap()
    })
}

/// The English command for a Spanish one. `None` leaves it to the AI, also for
/// “escribe un correo a Ana”: only quoted text is typed as it is.
pub fn english(input: &str) -> Option<String> {
    type Rules = (Vec<(Regex, &'static str)>, [Regex; 3]);
    static R: OnceLock<Rules> = OnceLock::new();
    let (phrases, [write, open, press]) = R.get_or_init(|| {
        (
            PHRASES
                .iter()
                .map(|(p, e)| (Regex::new(&format!("^(?:{p})$")).unwrap(), *e))
                .collect(),
            [
                Regex::new(r#"(?is)^escribe ["“«'‘](.+)["”»'’]\.?$"#).unwrap(),
                Regex::new(r"^(?:abre|abrir|ve a) (?:(?:el|la|los|las|mi|mis) )?(.+)$").unwrap(),
                Regex::new(r"^(?:pulsa|presiona|aprieta) (?:la tecla )?(.+)$").unwrap(),
            ],
        )
    });
    let spaced = input.split_whitespace().collect::<Vec<_>>().join(" ");
    let exact = lead().replace(&spaced, "").into_owned();
    if let Some(c) = write.captures(&exact) {
        return Some(format!("type {}", &c[1]));
    }
    let text = exact
        .to_lowercase()
        .trim_matches(|c: char| ".!¡?¿ ".contains(c))
        .trim_end_matches(" por favor")
        .trim_end_matches(',')
        .to_string();
    if let Some((_, english)) = phrases.iter().find(|(r, _)| r.is_match(&text)) {
        return Some(english.to_string());
    }
    if let Some(c) = open.captures(&text) {
        let name = c[1].trim_start_matches("aplicación ").trim();
        let known = PLACES.iter().find(|(es, _)| *es == name).map(|(_, en)| *en);
        return Some(format!("open {}", known.unwrap_or(name)));
    }
    if let Some(c) = press.captures(&text) {
        let keys: Vec<&str> = c[1]
            .split([' ', '+', '-'])
            .filter(|k| !k.is_empty() && *k != "flecha")
            .map(|k| {
                KEYS.iter()
                    .find(|(es, _)| *es == k)
                    .map_or(k, |(_, en)| *en)
            })
            .filter(|k| *k != "+")
            .collect();
        // Anything that isn't keys goes to the AI, such as “pulsa Enviar”.
        return Some(format!("press {}", keys.join("+")));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::local;

    fn does(text: &str) -> Option<(String, String)> {
        local(&english(text)?, "es", true).map(|s| (s.action.clone(), s.text().to_string()))
    }

    #[test]
    fn spanish_commands_do_the_same() {
        for (text, action, value) in [
            ("Baja", "scroll", ""),
            ("Desplázate hacia abajo", "scroll", ""),
            ("Flash, baja la página, por favor", "scroll", ""),
            ("sube un poco", "scroll", ""),
            ("Abre la calculadora", "open", "calculator"),
            ("abre Safari.", "open", "browser"),
            ("Abre mis descargas", "open", "downloads"),
            ("Escribe “Hola, Ana”", "type", "Hola, Ana"),
            ("Pulsa Comando A", "press", "primary+a"),
            ("pulsa intro", "press", "enter"),
            ("Haz una captura", "copy_region", ""),
            ("nueva pestaña", "press", "primary+t"),
            ("vuelve atrás", "press", "primary+["),
            ("haz clic", "click", ""),
        ] {
            let done = does(text).unwrap_or_else(|| panic!("{text}"));
            assert_eq!(
                (done.0.as_str(), done.1.as_str()),
                (action, value),
                "{text}"
            );
        }
    }

    #[test]
    fn everything_else_goes_to_the_ai() {
        for text in [
            "escribe un correo a Ana",
            "pulsa Enviar",
            "abre el informe de ayer",
            "baja el volumen",
            "sube las fotos",
            "¿qué dice esta página?",
            "scroll down",
            "pulsa el botón de enviar",
        ] {
            assert_eq!(does(text), None, "{text}");
        }
    }
}
