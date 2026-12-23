//! Decides whether a mistake would cost something. Port of `app/controls/cost.js`.
//! Local facts come first: the control's own name, the app in front and the
//! key. A model's declared effect can only add a question, never remove one.

use crate::commands::Step;
use regex::Regex;
use std::sync::OnceLock;

const DECLARED: [&str; 7] = ["pay", "sign", "delete", "run", "send", "move", "agree"];
/// The first match wins, so the most expensive reading is the one asked about.
const ORDER: [&str; 9] = [
    "pay", "secret", "sign", "delete", "run", "send", "record", "move", "agree",
];

/// These ask in every review mode, also “Never”: money, passwords and
/// signatures can't be taken back.
pub fn always(kind: Option<&str>) -> bool {
    matches!(kind, Some("pay" | "secret" | "sign"))
}

const PAY: &[&str] = &[
    "pay(?:ment)?",
    "buy",
    "purchase",
    "check ?out",
    "subscribe",
    "donate",
    "transfer",
    "withdraw",
    "bid",
    "book(?: (?:now|it|this|room|flight|ticket|table).*)?",
    "reserve",
    "order(?: now)?$",
    "(?:place|complete|submit|confirm) (?:your |my |the )?(?:order|booking|payment|purchase)",
    "pagar",
    "comprar",
    "reservar",
    "suscribir(?:se|me)?",
    "donar",
    "transferir",
    "(?:realizar|hacer|confirmar|finalizar|tramitar) (?:el |tu |mi )?(?:pedido|compra|pago|reserva)",
    "payer",
    "acheter",
    "commander",
    "bezahlen",
    "kaufen",
    "kostenpflichtig",
    "paga",
    "acquista",
    "betalen",
    "kopen",
    "оплатить",
    "купить",
    "zapłać",
    "kup",
];
const DELETE: &[&str] = &[
    "delete",
    "remove",
    "erase",
    "trash",
    "discard",
    "uninstall",
    "wipe",
    "destroy",
    "don[’']?t save",
    "clear (?:all|history|data)",
    "empty (?:trash|bin|recycle bin)",
    "(?:close|deactivate) account",
    "reset (?:all|everything|settings|device|this pc)",
    "format (?:disk|drive|card)",
    "eliminar",
    "borrar",
    "descartar",
    "vaciar",
    "desinstalar",
    "no guardar",
    "supprimer",
    "effacer",
    "löschen",
    "entfernen",
    "excluir",
    "apagar",
    "elimina",
    "verwijderen",
    "удалить",
    "usuń",
];
const SEND: &[&str] = &[
    "send",
    "post",
    "publish",
    "share",
    "submit",
    "tweet",
    "invite",
    "enviar",
    "publicar",
    "compartir",
    "compartilhar",
    "envoyer",
    "publier",
    "partager",
    "senden",
    "veröffentlichen",
    "teilen",
    "invia",
    "pubblica",
    "condividi",
    "verzenden",
    "delen",
    "отправить",
    "опубликовать",
    "wyślij",
];
const MOVE: &[&str] = &[
    "move",
    "rename",
    "new folder with selection",
    "replace",
    "mover",
    "renombrar",
    "reemplazar",
];
const AGREE: &[&str] = &[
    "allow",
    "authori[sz]e",
    "approve",
    "grant",
    "install",
    "deploy",
    "merge",
    "i agree",
    "permitir",
    "autorizar",
    "aprobar",
    "instalar",
    "acepto",
];
const SIGN: &[&str] = &[
    "sign(?: (?:now|here|document|and .*))?$",
    "e-?sign",
    "(?:adopt|accept|agree) and sign",
    "firmar",
    "signer",
    "unterschreiben",
    "unterzeichnen",
    "assinar",
    "firma (?:ora|qui)",
];

struct Rules {
    latin: Vec<(&'static str, fancy_regex::Regex)>,
    unspaced: Vec<(&'static str, Regex)>,
    harmless: Regex,
    terminals: Regex,
    messengers: Regex,
    mail: Regex,
    files: Regex,
    editing: Regex,
    commands: Regex,
}

fn rules() -> &'static Rules {
    static R: OnceLock<Rules> = OnceLock::new();
    R.get_or_init(|| {
        // Latin words need a boundary, so “Bookmarks” isn’t “Book”.
        let latin = [("pay", PAY), ("sign", SIGN), ("delete", DELETE), ("send", SEND), ("move", MOVE), ("agree", AGREE)]
            .into_iter()
            .map(|(kind, words)| {
                let pattern = format!(
                    r"(?i)(?<![\p{{L}}\p{{N}}])(?:{})(?![\p{{L}}\p{{N}}])",
                    words.join("|")
                );
                (kind, fancy_regex::Regex::new(&pattern).expect("cost pattern"))
            })
            .collect();
        // Scripts without spaces match anywhere in the name.
        let unspaced = [
            ("pay", r"支付|付款|购买|購買|下单|下單|订购|訂購|結帳|结账|結賬|購入|注文|支払|予約する|결제|구매|주문|지불|ادفع|شراء|دفع|भुगतान|खरीद"),
            ("delete", r"删除|刪除|移除|清空|卸载|解除安裝|削除|消去|ゴミ箱|삭제|제거|비우기|حذف|हटाएं|मिटाएं"),
            ("send", r"发送|發送|傳送|发布|發佈|發布|分享|提交|送信|投稿|共有|公開|보내기|전송|게시|공유|제출|إرسال|نشر|مشاركة|भेजें|साझा"),
            ("move", r"移动|移動|重命名|重新命名|名前を変更|이동|이름 변경"),
            ("agree", r"授权|授權|允许|允許|批准|安装|安裝|許可|承認|インストール|허용|승인|설치"),
        ]
        .into_iter()
        .map(|(kind, p)| (kind, Regex::new(p).unwrap()))
        .collect();
        Rules {
            latin,
            unspaced,
            harmless: Regex::new(
                r"(?i)^(?:orders|order (?:by|history)|posts$|bookings$|payments?$|shared|move (?:up|down))",
            )
            .unwrap(),
            terminals: Regex::new(r"(?i)terminal|iterm|warp|ghostty|kitty|alacritty|wezterm|hyper|tabby|rio\b|^(?:cmd|powershell|pwsh|conhost|wsl|bash|putty|mintty|openconsole)(?:\.exe)?$|vscode|^code(?: - insiders)?(?:\.exe)?$|cursor|todesktop|windsurf|vscodium|zed|jetbrains|idea64|pycharm|webstorm").unwrap(),
            messengers: Regex::new(r"(?i)mobilesms|whatsapp|telegram|signal|slack|discord|teams|messenger|wechat|xinwechat|line\b|kakao|viber|skype|zoom|lark|feishu|dingtalk").unwrap(),
            mail: Regex::new(r"(?i)apple\.mail|outlook|thunderbird|spark|airmail|olk(?:\.exe)?$").unwrap(),
            files: Regex::new(r"(?i)apple\.finder|^explorer(?:\.exe)?$").unwrap(),
            editing: Regex::new(r"(?i)^(?:shift\+)?(?:tab|escape|left|right|up|down|home|end|pageup|pagedown|backspace|[a-z0-9,./=\[\]-])$").unwrap(),
            commands: Regex::new(r"(?i)^(?:primary|ctrl|alt|shift)(?:\+(?:primary|ctrl|alt|shift))?\+(?:tab|left|right|up|down|home|end|pageup|pagedown|[a-z0-9,./=\[\]-])$").unwrap(),
        }
    })
}

/// What a control's name says it does, if anything expensive.
pub fn named(name: Option<&str>) -> Option<&'static str> {
    let name = name.filter(|n| !n.is_empty())?;
    let r = rules();
    if r.harmless.is_match(name) {
        return None;
    }
    for (kind, pattern) in &r.latin {
        let unspaced = r.unspaced.iter().find(|(k, _)| k == kind).map(|(_, p)| p);
        if pattern.is_match(name).unwrap_or(true) || unspaced.is_some_and(|p| p.is_match(name)) {
            return Some(kind);
        }
    }
    None
}

/// Return and Space press whatever is focused, so they need to know where.
fn submits(step: &Step, app: Option<&str>) -> Option<&'static str> {
    let r = rules();
    let Some(app) = app else {
        return Some("unknown");
    };
    if r.terminals.is_match(app) {
        return Some("run");
    }
    if r.messengers.is_match(app) {
        return Some("send");
    }
    if step.effect.as_deref() == Some("none") {
        None
    } else {
        Some("unknown")
    }
}

fn key(step: &Step, app: Option<&str>, mac: bool) -> Option<&'static str> {
    let r = rules();
    let chord = step.text().to_lowercase();
    if chord == "enter" || chord == "space" {
        return submits(step, app);
    }
    if chord == "shift+enter" {
        return None;
    }
    if chord.ends_with("+enter") {
        return Some("send");
    }
    if chord == "delete"
        || chord == "backspace"
        || chord.ends_with("+delete")
        || chord.ends_with("+backspace")
    {
        if chord == "backspace" {
            return None;
        }
        if chord == "delete" && (mac || app.is_some_and(|a| !r.files.is_match(a))) {
            return None;
        }
        return Some("delete");
    }
    if app.is_some_and(|a| r.mail.is_match(a)) && chord == "primary+shift+d" {
        return Some("send");
    }
    if chord == "primary+alt+v" {
        return Some("move");
    }
    // A pasted line break runs the command in front of it.
    let paste = matches!(
        chord.as_str(),
        "primary+v" | "primary+shift+v" | "ctrl+v" | "ctrl+shift+v"
    );
    if paste && app.is_none_or(|a| r.terminals.is_match(a)) {
        return Some(if app.is_some() { "run" } else { "unknown" });
    }
    if r.editing.is_match(&chord) || r.commands.is_match(&chord) {
        None
    } else {
        Some("unknown")
    }
}

/// Why this step could cost something, or `None` if it couldn't.
/// `item` is the name of the control under a click, when this computer knows it.
pub fn cost(step: &Step, item: Option<&str>, app: Option<&str>, mac: bool) -> Option<&'static str> {
    let mut found: Vec<Option<&'static str>> = Vec::new();
    let action = step.action.as_str();
    if action == "record" {
        found.push(Some("record"));
    }
    if let Some(effect) = step.effect.as_deref() {
        if let Some(d) = DECLARED.iter().find(|d| **d == effect) {
            found.push(Some(d));
        }
    }
    if action == "click" || action == "double_click" {
        match named(item) {
            Some(kind) => found.push(Some(kind)),
            // Nothing on this computer or in the request says what it does.
            None if item.is_none() && step.effect.as_deref() != Some("none") => {
                found.push(Some("unknown"))
            }
            None => {}
        }
    }
    if action == "press" {
        found.push(key(step, app, mac));
    }
    if action == "type" && step.text().contains(['\r', '\n']) {
        found.push(submits(step, app));
    }
    ORDER
        .iter()
        .find(|kind| found.contains(&Some(**kind)))
        .copied()
        .or(found.contains(&Some("unknown")).then_some("unknown"))
}

/// A video playing on this computer could say “Allow”. Money, deletion and
/// commands need a hand, and so does a click nobody can name.
pub fn needs_hand(step: &Step, kind: Option<&str>, has_item: bool) -> bool {
    matches!(
        kind,
        Some("pay" | "secret" | "sign" | "delete" | "run" | "unknown")
    ) || (step.is_click() && !has_item)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(effect: &str) -> Step {
        Step {
            x: Some(1.0),
            y: Some(1.0),
            effect: Some(effect.into()),
            ..Step::new("click")
        }
    }

    #[test]
    fn control_names() {
        assert_eq!(named(Some("Buy now")), Some("pay"));
        assert_eq!(named(Some("Bookmarks")), None);
        assert_eq!(named(Some("Orders")), None);
        assert_eq!(named(Some("Delete account")), Some("delete"));
        assert_eq!(named(Some("Don't Save")), Some("delete"));
        assert_eq!(named(Some("发送")), Some("send"));
        assert_eq!(named(Some("Open")), None);
    }

    #[test]
    fn signatures_and_spanish_names() {
        assert_eq!(named(Some("Sign")), Some("sign"));
        assert_eq!(named(Some("Adopt and Sign")), Some("sign"));
        assert_eq!(named(Some("Firmar")), Some("sign"));
        for harmless in ["Sign in", "Sign up", "Sign out", "Guardar", "Aceptar"] {
            assert_eq!(named(Some(harmless)), None, "{harmless}");
        }
        assert_eq!(named(Some("Realizar pedido")), Some("pay"));
        assert_eq!(named(Some("No guardar")), Some("delete"));
        assert_eq!(cost(&click("sign"), None, None, true), Some("sign"));
        for kind in ["pay", "secret", "sign"] {
            assert!(always(Some(kind)) && needs_hand(&click("none"), Some(kind), true));
        }
        assert!(!always(Some("send")) && !always(None));
    }

    #[test]
    fn unknown_clicks_ask_unless_the_model_says_none() {
        assert_eq!(cost(&click("none"), None, None, true), None);
        assert_eq!(cost(&click("send"), None, None, true), Some("send"));
        assert_eq!(cost(&click("pay"), Some("Back"), None, true), Some("pay"));
        let mut no_effect = click("none");
        no_effect.effect = None;
        assert_eq!(cost(&no_effect, None, None, true), Some("unknown"));
        // A declared effect never removes a named one.
        assert_eq!(cost(&click("none"), Some("Pay"), None, true), Some("pay"));
    }

    #[test]
    fn keys_depend_on_the_app() {
        let enter = Step {
            effect: Some("none".into()),
            ..Step::with_text("press", "enter")
        };
        assert_eq!(cost(&enter, None, None, true), Some("unknown"));
        assert_eq!(
            cost(&enter, None, Some("com.apple.Terminal"), true),
            Some("run")
        );
        assert_eq!(
            cost(&enter, None, Some("com.tinyspeck.slackmacgap"), true),
            Some("send")
        );
        assert_eq!(cost(&enter, None, Some("com.apple.Safari"), true), None);
        assert_eq!(
            cost(&Step::with_text("press", "primary+enter"), None, None, true),
            Some("send")
        );
        assert_eq!(
            cost(
                &Step::with_text("press", "primary+backspace"),
                None,
                None,
                true
            ),
            Some("delete")
        );
        assert_eq!(
            cost(&Step::with_text("press", "delete"), None, None, true),
            None
        );
        assert_eq!(
            cost(&Step::with_text("press", "primary+v"), None, None, true),
            Some("unknown")
        );
        assert_eq!(
            cost(
                &Step::with_text("press", "primary+c"),
                None,
                Some("com.apple.Safari"),
                true
            ),
            None
        );
        let typed = Step::with_text("type", "ls\n");
        assert_eq!(
            cost(&typed, None, Some("com.googlecode.iterm2"), true),
            Some("run")
        );
    }

    #[test]
    fn hands_for_money_and_unnamed_clicks() {
        assert!(needs_hand(&click("none"), None, false));
        assert!(!needs_hand(&click("none"), Some("send"), true));
        assert!(needs_hand(
            &Step::with_text("press", "enter"),
            Some("run"),
            false
        ));
    }
}
