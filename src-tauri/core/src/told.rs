//! What the person's own words already told Flash to send or press, so it
//! doesn't ask again. Only the request is read here: never the screen, and
//! never the AI's answer. Whatever isn't said plainly still gets a question.

use crate::commands::Step;
use crate::controls::{key, same};
use regex::Regex;
use std::sync::OnceLock;

const CARRY_ON: &str = "Carry on with this request.";

/// The request after "Carry on". Part of it may be done already, so what it
/// allowed doesn't count a second time.
pub fn carry_on(request: &str) -> String {
    format!("Carry on with this request. Part of it may already be done, so look at the screen first: {request}")
}

#[derive(Debug, Clone, PartialEq)]
enum Order {
    /// "Send it to Ana." One thing goes out.
    Send,
    /// "Share it" and "post it" often open a window first. One click on a
    /// button like that, which the AI says sends nothing yet.
    Open,
    /// "Press Install": the button with exactly these words.
    Press(String),
    /// "Press this": one click.
    This,
    /// "Press Enter".
    Key(String),
}

/// The orders in one request. Each one counts once.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Told(Vec<Order>);

const SEND: &str = "send|resend|forward|submit|(?:re)?(?:envia|envie|manda|mande)(?:me|te|se|le|les|nos)?(?:l[oa]s?)?|(?:re)?(?:enviar|mandar)(?:me|te|se|le|les|nos)?(?:l[oa]s?)?|(?:re)?(?:envies|mandes)";
const SHARE: &str = "share|post|publish|tweet|(?:publica|publique|comparte|comparta|publicar|compartir)(?:me|te|se|le|les|nos)?(?:l[oa]s?)?|publiques|compartas";
const PRESS: &str = "press|(?:double[ -]|right[ -])?click|tap|hit|push|(?:pulsa|pulse|presiona|presione|aprieta|apriete|toca|toque|clica|pincha|oprime|pulsar|presionar|apretar|tocar|clicar|pinchar)(?:l[oae])?|pulses|presiones|aprietes|toques|(?:haz|haga|hacer|hagas|da|dale|dar)(?:le)? (?:doble )?clic|dale (?:al?|en)";

struct Rules {
    quoted: Regex,
    split: Regex,
    lead: Regex,
    send: Regex,
    share: Regex,
    press: Regex,
    press_it: Regex,
    dictates: Regex,
    refers: Regex,
    refuses: Regex,
    fine: Regex,
    first: Regex,
    article: Regex,
    tail: Regex,
    this: Regex,
}

fn rules() -> &'static Rules {
    static R: OnceLock<Rules> = OnceLock::new();
    R.get_or_init(|| {
        let r = |p: &str| Regex::new(p).expect("told pattern");
        Rules {
            quoted: r(r#""[^"]*"|“[^”]*”|«[^»]*»"#),
            split: r(r"[.,;:!?\n…]+(?:\s|$)|\n|\s(?:and|then|y|e|luego|despues|entonces)\s"),
            lead: r(r"^(?:(?:and|then|y|e|hey|hi|ok|okay|oye|hola|vale|flash|please|por favor|now|ahora|just|also|tambien|finally|finalmente|luego|despues|entonces|after that|go ahead|(?:can|could|would|will) you|i (?:want|need|would like) (?:you )?to|i'd like (?:you )?to|puedes|podrias|quiero(?: que)?|necesito(?: que)?|me|lo|la|los|las|se|le|les)\s+)+"),
            send: r(&format!(r"^(?:{SEND})(?:\s|$)")),
            share: r(&format!(r"^(?:{SHARE})(?:\s|$)")),
            press: r(&format!(r"^(?:{PRESS})(?:\s+|$)")),
            press_it: r(r"^(?:pulsa|pulse|presiona|presione|aprieta|apriete|toca|toque|clica|pincha|oprime|pulsar|presionar|apretar|tocar|clicar|pinchar)l[oa]$"),
            // What follows can be words for the message, not for Flash.
            dictates: r(r"^(?:write|type|say|tell|reply|answer|draft|escrib\w*|di|dile|diles|decir\w*|responde\w*|contesta\w*|redacta\w*)\s|\s(?:that|saying|says?|que|diciendo|dice|diga)(?:\s|$)|:"),
            refers: r(r"^\S+\s*(?:$|(?:it|this|that|them|the (?:message|email|mail|post|text|reply|file)|el (?:mensaje|correo|texto|archivo)|la respuesta|esto|eso)(?:\s|$))|^\S+l[oa]s?(?:\s|$)"),
            refuses: r(&format!(
                r"\b(?:don'?t|do not|never|not|without|no|nunca|sin)\s+(?:(?:actually|yet|ever|me|te|se|lo|la|los|las|le|les|you|want|to)\s+)*(?:{SEND}|{SHARE}|{PRESS}|(?:send|resend|forward|submitt?|shar|post|publish|tweet|press|click|tapp?)ing|do it|lo hagas)\b"
            )),
            fine: r(r"\b(?:(?:don'?t|do not|no need to|without|never|no|sin)\s+(?:ask(?:ing)?|check(?:ing)?|confirm(?:ing)?|wait(?:ing)?|me)(?:\s+(?:me|with me|for me|preguntes|pidas|esperes))?|sin (?:preguntar(?:me)?|esperar|confirmar))\b"),
            first: r(r"\b(?:ask me|check with me|confirm|wait|hold on|not yet|let me (?:see|check|read|look|review)|show me (?:it )?(?:first|before)|before (?:you )?(?:send|shar|post|press)\w*|preguntame|preguntarme|confirma\w*|consultame|avisame|ensename|muestrame|espera\w*|todavia no|aun no|antes de)\b"),
            article: r(r"^(?:(?:on|to|the|el|la|los|las|en|al?|sobre|button|boton|tecla|key|link|enlace|que dice|de)\s+)+"),
            tail: r(r"\s+(?:button|boton|key|link|please|por favor|now|ahora|for me|once|twice)$"),
            this: r(r"^(?:this|that|it|here|there|(?:this|that|este|esta|ese|esa) (?:one|button|link|icon|thing|boton|enlace|icono)|este|esta|esto|ese|esa|eso|aqui|ahi)(?: (?:button|link|here|there|de aqui|de ahi))?$"),
        }
    })
}

/// Lowercase and without accents, because typed and recognized text often
/// leaves them out.
fn fold(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' => 'a',
            'é' | 'è' => 'e',
            'í' | 'ì' => 'i',
            'ó' | 'ò' => 'o',
            'ú' | 'ù' | 'ü' => 'u',
            '’' => '\'',
            '¿' | '¡' => ' ',
            c => c,
        })
        .collect()
}

impl Told {
    /// Read a request. `None` of it counts if part of it says not to, or to
    /// ask first.
    pub fn new(request: &str) -> Told {
        let r = rules();
        if request.starts_with(CARRY_ON) {
            return Told::default();
        }
        let text = fold(request);
        // Quoted words are for the message or the name of a button.
        let plain = r.quoted.replace_all(&text, " \" ");
        if r.refuses.is_match(&plain) || r.first.is_match(&r.fine.replace_all(&plain, " ")) {
            return Told::default();
        }
        let mut orders = Vec::new();
        let mut dictating = false;
        // Splits outside quotes only, so “Save and share” stays one name.
        for clause in clauses(&text) {
            let clause = clause.trim();
            let words = r.lead.replace(clause, "");
            let sends = r.send.is_match(&words);
            let shares = r.share.is_match(&words);
            if sends || shares {
                if !dictating || r.refers.is_match(&words) {
                    push_send(&mut orders, shares);
                }
            } else if r.press_it.is_match(&words) {
                orders.push(Order::This);
            } else if let Some(verb) = r.press.find(&words) {
                if let Some(order) = press(&words[verb.end()..], &mut orders) {
                    orders.push(order);
                }
            }
            dictating = dictating || r.dictates.is_match(&r.quoted.replace_all(clause, " "));
        }
        Told(orders)
    }

    /// The order this step carries out, if the request has one for it. `kind`
    /// is what the step could cost. Paying, passwords, signing, deleting and
    /// running commands are never covered.
    pub fn covers(&self, step: &Step, kind: Option<&str>, item: Option<&str>) -> Option<usize> {
        let find = |test: &dyn Fn(&Order) -> bool| self.0.iter().position(test);
        let key = |order: &Order| matches!(order, Order::Key(k) if step.action == "press" && k == step.text());
        match kind {
            Some("send") => {
                let opens = step.is_click() && step.effect.as_deref() == Some("none");
                find(&|o| opens && *o == Order::Open)
                    .or_else(|| find(&|o| named(o, step, item) || key(o)))
                    .or_else(|| find(&|o| *o == Order::Send))
                    .or_else(|| find(&|o| *o == Order::This && step.is_click()))
            }
            Some("move" | "agree") => find(&|o| named(o, step, item))
                .or_else(|| find(&|o| *o == Order::This && step.is_click() && item.is_some())),
            // Return in an app where Flash can't tell what it does.
            Some("unknown") => find(&key),
            _ => None,
        }
    }

    /// An order was carried out. The next step like it needs its own.
    pub fn done(&mut self, order: usize) {
        if order < self.0.len() {
            self.0.remove(order);
        }
    }
}

fn clauses(text: &str) -> Vec<&str> {
    let r = rules();
    let quotes: Vec<_> = r.quoted.find_iter(text).map(|m| m.range()).collect();
    let mut out = Vec::new();
    let mut start = 0;
    for m in r.split.find_iter(text) {
        if quotes.iter().any(|q| q.contains(&m.start())) {
            continue;
        }
        // Keep a colon: what follows it is often dictated.
        let end = m.start() + usize::from(m.as_str().starts_with(':'));
        out.push(&text[start..end]);
        start = m.end();
    }
    out.push(&text[start..]);
    out
}

fn push_send(orders: &mut Vec<Order>, shares: bool) {
    if shares {
        orders.push(Order::Open);
    }
    orders.push(Order::Send);
}

/// What "press …" is about.
fn press(target: &str, orders: &mut Vec<Order>) -> Option<Order> {
    let r = rules();
    let mut target = target.trim().to_string();
    loop {
        let shorter = r.tail.replace(&target, "").into_owned();
        if shorter == target || r.this.is_match(&target) {
            break;
        }
        target = shorter;
    }
    if r.this.is_match(&target) {
        return Some(Order::This);
    }
    let target = r.article.replace(&target, "");
    if r.this.is_match(&target) {
        return Some(Order::This);
    }
    let target = target.trim_matches(|c: char| c.is_whitespace() || "\"“”«»'".contains(c));
    if key(target).is_empty() {
        return None;
    }
    let words = format!("press {target}");
    let step = crate::commands::local(&words, "en", true).or_else(|| {
        crate::spanish::english(&format!("pulsa {target}"))
            .and_then(|english| crate::commands::local(&english, "en", true))
    });
    if let Some(step) = step.filter(|s| s.action == "press") {
        return Some(Order::Key(step.text().to_string()));
    }
    // "Press Send" is done with Return as often as with the button.
    let shares = r.share.is_match(target);
    if shares || r.send.is_match(target) {
        push_send(orders, shares);
        return None;
    }
    Some(Order::Press(target.to_string()))
}

/// Whether the person said the words on this button.
fn named(order: &Order, step: &Step, item: Option<&str>) -> bool {
    let (Order::Press(said), Some(item), true) = (order, item, step.is_click()) else {
        return false;
    };
    let (said, item) = (fold(said), fold(item));
    if same(&said, &item) {
        return true;
    }
    // "Install in the App Store" is about "Install".
    let (said, item) = (key(&said), key(&item));
    !item.is_empty()
        && said.strip_prefix(item.as_str()).is_some_and(|rest| {
            [" in ", " on ", " for ", " to ", " en ", " de ", " para "]
                .iter()
                .any(|w| rest.starts_with(w))
        })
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

    fn enter() -> Step {
        Step::with_text("press", "enter")
    }

    /// How many messages in a row go out without a question.
    fn sends(request: &str) -> usize {
        let mut told = Told::new(request);
        let mut count = 0;
        while let Some(i) = told.covers(&enter(), Some("send"), None) {
            told.done(i);
            count += 1;
        }
        count
    }

    fn presses(request: &str, kind: &str, item: &str) -> bool {
        Told::new(request)
            .covers(&click("none"), Some(kind), Some(item))
            .is_some()
    }

    #[test]
    fn said_to_send() {
        for text in [
            "Send this to Ana",
            "send hi to Ana on WhatsApp.",
            "Flash, can you send it?",
            "Open Slack and send Bob the link",
            "open Discord, go to Bridgemont, then send hello",
            "Write I'm running late to Ana and send it",
            "Write an email to Bob saying thanks and send the email",
            "I want you to send this to Ana",
            "Send it without asking me",
            "Send it, don't ask me",
            "Forward this to Bob",
            "Post this on X",
            "Type hello and press Send",
            "Click on the send button",
            "Press submit",
            "Send Ana a message saying don't wait up",
            "Envía esto a Ana",
            "envia esto a ana",
            "Envíaselo a Ana",
            "Mándale un mensaje a Ana que llego tarde",
            "Abre WhatsApp y manda hola a Ana",
            "¿Puedes enviar esto a Ana?",
            "Quiero que le envíes esto a Ana",
            "Escribe hola a Ana y envíalo",
            "Publica esto en X",
            "Pulsa enviar",
            "Pulsa el botón de Enviar",
            "Dale a enviar",
            "Haz clic en Enviar",
            "Envíalo sin preguntarme",
            "Envíalo, no me preguntes",
        ] {
            assert_eq!(sends(text), 1, "{text}");
        }
        assert_eq!(sends("Send hi to Ana and send hello to Bob"), 2);
    }

    #[test]
    fn not_said_to_send() {
        for text in [
            "Write an email to Bob",
            "Reply to Ana",
            "Escribe un correo a Ana",
            "Open Mail",
            "Don't send it",
            "Write to Ana but don't send it",
            "Write to Ana, do not send it yet",
            "Send it to Ana, but ask me first",
            "Send it to Ana, wait, let me check",
            "Send this to Ana but never press send",
            "Escribe a Ana pero no lo envíes",
            "Escríbelo sin enviarlo",
            "Envíalo a Ana pero pregúntame antes",
            "Read what Ana sent me",
            "Find the Send button",
            "Where do I send this?",
            "How do I press Send?",
            "Did you send it?",
            "Type \"please send this\" in Notes",
            "Escribe «envía esto» en Notas",
            "Tell Ana to buy milk and send Bob the list",
            "Write call me and send Bob the file",
            "Press Sender",
        ] {
            assert_eq!(sends(text), 0, "{text}");
        }
        assert_eq!(sends(&carry_on("Send this to Ana")), 0);
    }

    #[test]
    fn said_to_press() {
        for (text, item) in [
            ("Press Install", "Install"),
            ("click the \"Save and rename\" button", "Save and rename"),
            ("Press Install in the App Store", "Install"),
            ("Open the page and click on Authorize", "Authorize"),
            ("Pulsa Instalar", "Instalar"),
            ("Haz clic en el botón Autorizar", "Autorizar"),
            ("Press this", "Install"),
            ("press to this", "Install"),
            ("Click this button", "Install"),
            ("Pulsa esto", "Instalar"),
            ("Púlsalo", "Instalar"),
            ("Pulsa este botón", "Instalar"),
        ] {
            assert!(presses(text, "agree", item), "{text}");
        }
        for (text, item) in [
            ("Install the app", "Install"),
            ("Press Install", "Allow full access"),
            ("Press Install", "Install and allow access"),
            ("Don't press Install", "Install"),
            ("No pulses Instalar", "Instalar"),
            ("Press Play", "Install"),
            ("Send this to Ana", "Install"),
        ] {
            assert!(!presses(text, "agree", item), "{text}");
        }
        // It's still one press.
        let mut told = Told::new("Press this");
        let first = told.covers(&click("send"), Some("send"), None).unwrap();
        told.done(first);
        assert_eq!(told.covers(&click("send"), Some("send"), None), None);
    }

    #[test]
    fn said_to_press_a_key() {
        for text in ["Press Enter", "write hi and press enter", "Pulsa intro"] {
            let told = Told::new(text);
            assert!(
                told.covers(&enter(), Some("send"), None).is_some(),
                "{text}"
            );
            assert!(
                told.covers(&enter(), Some("unknown"), None).is_some(),
                "{text}"
            );
            assert_eq!(told.covers(&enter(), Some("run"), None), None, "{text}");
        }
        assert_eq!(
            Told::new("Press Tab").covers(&enter(), Some("send"), None),
            None
        );
    }

    #[test]
    fn what_cant_be_taken_back_still_asks() {
        for text in ["Press this", "Press Delete", "Press Pay", "Send this"] {
            for kind in ["pay", "secret", "sign", "delete", "run", "record"] {
                for item in ["Delete", "Pay"] {
                    assert!(!presses(text, kind, item), "{text} {kind}");
                }
            }
        }
        // Nobody can tell what this click does.
        assert_eq!(
            Told::new("Send this").covers(&click("send"), Some("unknown"), None),
            None
        );
    }

    #[test]
    fn sharing_opens_a_window_first() {
        let mut told = Told::new("Share this with Ana");
        for step in [click("none"), click("send")] {
            let i = told.covers(&step, Some("send"), Some("Share")).unwrap();
            told.done(i);
        }
        assert_eq!(
            told.covers(&click("send"), Some("send"), Some("Share")),
            None
        );
        assert_eq!(
            told.covers(&click("none"), Some("send"), Some("Share")),
            None
        );
    }
}
