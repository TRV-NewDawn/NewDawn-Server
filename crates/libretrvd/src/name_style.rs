//! What New Dawn's client takes as the look of a name, checked here too, so that an admin learns why it would show a
//! plain one. The rules are those of the client's own `name_style.rs`; change both together.

use std::collections::HashMap;
use std::fmt::Write;

const LONGEST_MARKUP: usize = 1024;
const LONGEST_CSS: usize = 2048;
const MOST_ELEMENTS: usize = 64;
/// Seconds between two steps of an animation. Anything faster flickers.
const SHORTEST_STEP: f32 = 0.33;
const LEAST_SEEN: u8 = 128;

/// Ready for a page.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Styled {
    pub(crate) markup: String,
    pub(crate) css: String,
}

/// `id` keeps the classes and animations of players apart.
pub(crate) fn prepare(id: i64, name: &str, markup: &str, css: &str) -> Result<Styled, String> {
    if markup.len() > LONGEST_MARKUP {
        return Err(format!("The HTML is longer than {LONGEST_MARKUP} bytes."));
    }
    if css.len() > LONGEST_CSS {
        return Err(format!("The CSS is longer than {LONGEST_CSS} bytes."));
    }
    let own = format!("n{:x}-", id as u64);
    let inner = match markup.trim() {
        "" => encoded(name),
        markup => markup_of(markup, name, &own)?,
    };
    let css = Sheet::read(css, &own)?;
    Ok(Styled {
        markup: format!("<span class=\"{own}name\">{inner}</span>"),
        css: css.out,
    })
}

/// Braces would begin an expression in a page.
fn encoded(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' | '<' | '>' | '"' | '{' | '}' => _ = write!(out, "&#{};", u32::from(c)),
            _ => out.push(c),
        }
    }
    out
}

fn decoded(text: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut parts = text.split('&');
    out += parts.next().unwrap_or_default();
    for part in parts {
        let known = [
            ("amp;", '&'),
            ("lt;", '<'),
            ("gt;", '>'),
            ("quot;", '"'),
            ("#39;", '\''),
        ];
        let known = known.iter().find(|(own, _)| part.starts_with(own));
        let Some((own, c)) = known else {
            return Err("& has to be written as &amp;.".into());
        };
        out.push(*c);
        out += &part[own.len()..];
    }
    Ok(out)
}

fn is_word(text: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text.len() <= 32
        && text.chars().all(is_part)
}

fn markup_of(markup: &str, name: &str, own: &str) -> Result<String, String> {
    let (mut out, mut text) = (String::new(), String::new());
    let mut open: Vec<&str> = Vec::new();
    let mut count = 0;
    let mut rest = markup;
    while !rest.is_empty() {
        let Some(after) = rest.strip_prefix('<') else {
            let end = rest.find('<').unwrap_or(rest.len());
            let part = decoded(&rest[..end])?;
            out += &encoded(&part);
            text += &part;
            rest = &rest[end..];
            continue;
        };
        let end = after.find('>').ok_or("A tag has no >.")?;
        let tag = after[..end].trim();
        rest = &after[end + 1..];
        if let Some(closed) = tag.strip_prefix('/') {
            if open.pop() != Some(closed.trim()) {
                return Err(format!("</{}> closes nothing.", closed.trim()));
            }
            out += "</span>";
            continue;
        }
        let (kind, given) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let looks = match kind {
            "span" => "",
            "b" => " style=\"font-weight: bold\"",
            "i" => " style=\"font-style: italic\"",
            _ => return Err(format!("<{kind}> can't be used, only <span>, <b> and <i>.")),
        };
        count += 1;
        if count > MOST_ELEMENTS {
            return Err(format!("There are more than {MOST_ELEMENTS} tags."));
        }
        out += "<span";
        let given = given.trim();
        if !given.is_empty() {
            let classes = given
                .strip_prefix("class")
                .and_then(|own| own.trim_start().strip_prefix('='))
                .map(str::trim);
            let classes = classes.and_then(|own| {
                let quote = own.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                own[1..].strip_suffix(quote)
            });
            let classes = classes.ok_or("Tags can only have a class.")?;
            out += " class=\"";
            for class in classes.split_whitespace() {
                if !is_word(class) {
                    return Err(format!("{class} can't be a class."));
                }
                _ = write!(out, "{own}{class} ");
            }
            out.push('"');
        }
        out += looks;
        out.push('>');
        open.push(kind);
    }
    if let Some(kind) = open.pop() {
        return Err(format!("<{kind}> is never closed."));
    }
    match text == name {
        true => Ok(out),
        false => Err("The text has to be the player's name.".into()),
    }
}

struct Sheet {
    out: String,
}

impl Sheet {
    fn read(css: &str, own: &str) -> Result<Sheet, String> {
        let css = without_comments(css)?;
        if let Some(c) = css.chars().find(|c| "\\\"'<>&*".contains(*c)) {
            return Err(format!("{c} can't be used in the CSS."));
        }
        let mut sheet = Sheet { out: String::new() };
        let mut steps: HashMap<&str, f32> = HashMap::new();
        let mut rules = Vec::new();
        let mut rest = css.trim();
        while !rest.is_empty() {
            let open = rest.find('{').ok_or("A rule has no {.")?;
            let head = rest[..open].trim();
            let end = closing(&rest[open..]).ok_or("A { is never closed.")? + open;
            let block = &rest[open + 1..end];
            rest = rest[end + 1..].trim_start();
            if let Some(name) = head.strip_prefix("@keyframes") {
                let name = name.trim();
                if !is_word(name) {
                    return Err(format!("{name} can't be the name of an animation."));
                }
                let (frames, step) = frames(block)?;
                _ = writeln!(sheet.out, "@keyframes {own}{name} {{{frames}}}");
                steps.insert(name, step);
            } else {
                rules.push((head, block));
            }
        }
        for (head, block) in rules {
            let mut selectors = Vec::new();
            for one in head.split(',') {
                let class = one.trim().strip_prefix('.').filter(|own| is_word(own));
                let class = class.ok_or_else(|| {
                    format!("{} can't be styled, only classes like .name.", one.trim())
                })?;
                selectors.push(format!(".{own}{class}"));
            }
            let declared = declared(block, |property, value| match property {
                "animation" => animations(value, own, &steps),
                _ => plain(property, value),
            })?;
            _ = writeln!(sheet.out, "{} {{{declared}}}", selectors.join(", "));
        }
        Ok(sheet)
    }
}

fn without_comments(css: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out += &rest[..start];
        let end = rest[start + 2..].find("*/");
        rest = &rest[start + 2 + end.ok_or("A comment never ends.")? + 2..];
        out.push(' ');
    }
    Ok(out + rest)
}

/// Where the `}` for the `{` at the beginning is.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 1 => return Some(at),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn declared(
    block: &str,
    mut value_of: impl FnMut(&str, &str) -> Result<String, String>,
) -> Result<String, String> {
    let mut out = String::new();
    for own in block
        .split(';')
        .map(str::trim)
        .filter(|own| !own.is_empty())
    {
        let (property, value) = own
            .split_once(':')
            .ok_or_else(|| format!("{own} has no :."))?;
        let property = property.trim().to_ascii_lowercase();
        let value = value_of(&property, value.trim())?;
        _ = write!(out, "{property}: {value}; ");
    }
    Ok(out)
}

/// The frames, and the shortest part between two of them.
fn frames(block: &str) -> Result<(String, f32), String> {
    let mut out = String::new();
    let mut places = Vec::new();
    let mut rest = block.trim();
    while !rest.is_empty() {
        let open = rest.find('{').ok_or("A step of an animation has no {.")?;
        let end = closing(&rest[open..]).ok_or("A { is never closed.")? + open;
        let mut heads = Vec::new();
        for head in rest[..open].split(',').map(str::trim) {
            let place = match head {
                "from" => Some(0.0),
                "to" => Some(100.0),
                _ => head.strip_suffix('%').and_then(number),
            };
            let place = place.filter(|own| (0.0..=100.0).contains(own));
            let place = place.ok_or_else(|| format!("{head} is no step of an animation."))?;
            places.push(place);
            heads.push(format!("{place}%"));
        }
        let declared = declared(&rest[open + 1..end], plain)?;
        _ = write!(out, "{} {{{declared}}} ", heads.join(", "));
        rest = rest[end + 1..].trim_start();
    }
    if places.is_empty() {
        return Err("An animation has no steps.".into());
    }
    places.extend([0.0, 100.0]);
    places.sort_by(f32::total_cmp);
    places.dedup();
    let gaps = places.windows(2).map(|two| (two[1] - two[0]) / 100.0);
    Ok((out, gaps.fold(1.0, f32::min)))
}

fn number(text: &str) -> Option<f32> {
    let is_plain = |c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+');
    let own = text.chars().all(is_plain).then(|| text.parse::<f32>().ok());
    own.flatten().filter(|own| own.is_finite())
}

fn within(text: &str, least: f32, most: f32) -> Option<f32> {
    number(text).filter(|own| (least..=most).contains(own))
}

fn length(text: &str, least: f32, most: f32) -> Option<String> {
    let value = text.strip_suffix("dp").or_else(|| text.strip_suffix("px"));
    let value = value.or((text == "0").then_some(text))?;
    within(value, least, most).map(|value| format!("{value}dp"))
}

/// As `#rrggbbaa`.
fn color(text: &str) -> Option<String> {
    const NAMED: [(&str, &str); 20] = [
        ("white", "ffffff"),
        ("black", "000000"),
        ("red", "ff0000"),
        ("green", "008000"),
        ("blue", "0000ff"),
        ("yellow", "ffff00"),
        ("orange", "ffa500"),
        ("purple", "800080"),
        ("pink", "ffc0cb"),
        ("cyan", "00ffff"),
        ("aqua", "00ffff"),
        ("magenta", "ff00ff"),
        ("fuchsia", "ff00ff"),
        ("lime", "00ff00"),
        ("gold", "ffd700"),
        ("silver", "c0c0c0"),
        ("gray", "808080"),
        ("grey", "808080"),
        ("teal", "008080"),
        ("navy", "000080"),
    ];
    let text = text.to_ascii_lowercase();
    if let Some((_, own)) = NAMED.iter().find(|(name, _)| *name == text) {
        return Some(format!("#{own}ff"));
    }
    if let Some(digits) = text.strip_prefix('#') {
        if !digits.bytes().all(|own| own.is_ascii_hexdigit()) {
            return None;
        }
        let twice = || digits.chars().flat_map(|c| [c, c]).collect::<String>();
        return match digits.len() {
            3 => Some(format!("#{}ff", twice())),
            4 => Some(format!("#{}", twice())),
            6 => Some(format!("#{digits}ff")),
            8 => Some(format!("#{digits}")),
            _ => None,
        };
    }
    let (name, inner) = text.strip_suffix(')')?.split_once('(')?;
    plain_color(name, inner)
}

fn clear_color(text: &str) -> Option<String> {
    let own = color(text)?;
    let alpha = u8::from_str_radix(own.get(7..9)?, 16).ok()?;
    (alpha >= LEAST_SEEN).then_some(own)
}

/// Splits where no round brackets are around.
fn parts(text: &str, at: impl Fn(char) -> bool) -> Vec<&str> {
    let (mut depth, mut from) = (0, 0);
    let mut out = Vec::new();
    for (place, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 && at(c) => {
                out.push(text[from..place].trim());
                from = place + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(text[from..].trim());
    out.retain(|own| !own.is_empty());
    out
}

fn plain(property: &str, value: &str) -> Result<String, String> {
    let one_of = |all: &[&str]| all.contains(&value).then(|| value.to_owned());
    let taken = match property {
        "color" => clear_color(value),
        "background-color" => match value {
            "transparent" => Some("#00000000".into()),
            _ => color(value),
        },
        "opacity" => within(value, 0.5, 1.0).map(|own| own.to_string()),
        "font-weight" => one_of(&[
            "normal", "bold", "100", "200", "300", "400", "500", "600", "700", "800", "900",
        ]),
        "font-style" => one_of(&["normal", "italic"]),
        "text-decoration" => one_of(&["none", "underline", "overline", "line-through"]),
        "letter-spacing" => match value {
            "normal" => Some("0dp".into()),
            _ => length(value, -1.0, 4.0),
        },
        "font-effect" => effects(value),
        "transform" => transforms(value),
        "transition" => Some("none".into()),
        "animation" => return Err("An animation can't begin another one.".into()),
        _ => return Err(format!("{property} can't be used.")),
    };
    taken.ok_or_else(|| format!("{property} can't be {value}."))
}

fn effects(value: &str) -> Option<String> {
    if value == "none" {
        return Some(value.into());
    }
    let all = parts(value, |c| c == ',');
    if all.is_empty() || all.len() > 3 {
        return None;
    }
    let all = all.into_iter().map(|own| {
        let (kind, inner) = own.strip_suffix(')')?.split_once('(')?;
        let kind = kind.trim();
        let lengths = match kind {
            "outline" => 1..=1,
            "shadow" => 2..=2,
            "glow" => 1..=4,
            _ => return None,
        };
        let inner = parts(inner, char::is_whitespace);
        let (last, sizes) = inner.split_last()?;
        if !lengths.contains(&sizes.len()) {
            return None;
        }
        let least = if kind == "outline" { 0.0 } else { -6.0 };
        let sizes: Option<Vec<_>> = sizes.iter().map(|own| length(own, least, 6.0)).collect();
        Some(format!("{kind}({} {})", sizes?.join(" "), color(last)?))
    });
    Some(all.collect::<Option<Vec<_>>>()?.join(", "))
}

fn transforms(value: &str) -> Option<String> {
    if value == "none" {
        return Some(value.into());
    }
    let all = parts(value, char::is_whitespace);
    if all.is_empty() || all.len() > 3 {
        return None;
    }
    let all = all.into_iter().map(|own| {
        let (kind, inner) = own.strip_suffix(')')?.split_once('(')?;
        let turned = |own: &str| {
            let value = within(own.strip_suffix("deg")?, -10.0, 10.0)?;
            Some(format!("{value}deg"))
        };
        let sized = |own: &str| within(own, 0.8, 1.2).map(|own| own.to_string());
        let moved = |own: &str| length(own, -4.0, 4.0);
        let inner: Vec<_> = inner.split(',').map(str::trim).collect();
        let inner: Option<Vec<_>> = match (kind, inner.len()) {
            ("translate", 1 | 2) | ("translateX" | "translateY", 1) => {
                inner.into_iter().map(moved).collect()
            }
            ("scale", 1 | 2) | ("scaleX" | "scaleY", 1) => inner.into_iter().map(sized).collect(),
            ("rotate" | "skewX" | "skewY", 1) => inner.into_iter().map(turned).collect(),
            _ => None,
        };
        Some(format!("{kind}({})", inner?.join(", ")))
    });
    Some(all.collect::<Option<Vec<_>>>()?.join(" "))
}

/// `steps` has the shortest part between two steps of each animation.
fn animations(value: &str, own: &str, steps: &HashMap<&str, f32>) -> Result<String, String> {
    if value == "none" {
        return Ok(value.into());
    }
    let mut out = Vec::new();
    for one in parts(value, |c| c == ',') {
        let (mut name, mut seconds) = (None, None);
        let mut written = Vec::new();
        for part in one.split_whitespace() {
            let time = part
                .strip_suffix('s')
                .and_then(|own| match own.strip_suffix('m') {
                    Some(own) => number(own).map(|own| own / 1000.0),
                    None => number(own),
                });
            if let Some(time) = time.filter(|own| (0.0..=60.0).contains(own)) {
                seconds.get_or_insert(time);
                written.push(format!("{time}s"));
            } else if let Some(tween) = tween(part) {
                written.push(tween.into());
            } else if matches!(part, "infinite" | "alternate")
                || part.parse::<u16>().is_ok_and(|own| own > 0)
            {
                written.push(part.into());
            } else if let Some(step) = steps.get(part)
                && name.replace(*step).is_none()
            {
                written.push(format!("{own}{part}"));
            } else {
                return Err(format!("animation can't have {part}."));
            }
        }
        let (Some(step), Some(seconds)) = (name, seconds) else {
            return Err("animation needs a time and the name of @keyframes.".into());
        };
        // A little less, for what thirds and sevenths of 100% lose.
        if step * seconds < SHORTEST_STEP - 0.005 {
            return Err(format!(
                "The animation is too fast, each step has to take {SHORTEST_STEP} seconds."
            ));
        }
        out.push(written.join(" "));
    }
    match out.len() {
        1..=3 => Ok(out.join(", ")),
        _ => Err("There can be one to three animations.".into()),
    }
}

/// The names in a browser and in a page differ.
fn tween(text: &str) -> Option<&'static str> {
    Some(match text {
        "linear" | "linear-in-out" => "linear-in-out",
        "ease" | "ease-in-out" | "sine-in-out" => "sine-in-out",
        "ease-in" | "sine-in" => "sine-in",
        "ease-out" | "sine-out" => "sine-out",
        _ => return None,
    })
}

/// `rgb`, `rgba`, `hsl` and `hsla`.
fn plain_color(name: &str, inner: &str) -> Option<String> {
    let parts = inner.split([',', '/', ' ', '\t', '\n']);
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
    let number = |text: &str, whole: f32| match text.strip_suffix('%') {
        Some(text) => text.parse::<f32>().ok().map(|part| part / 100.0),
        None => text.parse::<f32>().ok().map(|part| part / whole),
    };
    let (&[a, b, c], alpha) = parts.split_first_chunk::<3>()?;
    let alpha = match alpha {
        [] => 1.0,
        [own] => number(own, 1.0)?,
        _ => return None,
    };
    let alpha = if alpha > 1.0 { alpha / 255.0 } else { alpha };
    let rgb = match name.to_ascii_lowercase().as_str() {
        "rgb" | "rgba" => [number(a, 255.0)?, number(b, 255.0)?, number(c, 255.0)?],
        "hsl" | "hsla" => {
            let hue = a.trim_end_matches("deg").parse::<f32>().ok()?;
            let (saturation, light) = (number(b, 100.0)?, number(c, 100.0)?);
            let wide = saturation.clamp(0.0, 1.0) * light.min(1.0 - light);
            [0.0, 8.0, 4.0].map(|n: f32| {
                let k = (n + hue / 30.0).rem_euclid(12.0);
                light - wide * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
            })
        }
        _ => return None,
    };
    let mut out = String::from("#");
    for part in rgb.into_iter().chain([alpha]) {
        out += &format!("{:02x}", (part.clamp(0.0, 1.0) * 255.0).round() as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(markup: &str, css: &str) -> Result<Styled, String> {
        prepare(7, "Bob<3", markup, css)
    }

    #[test]
    fn what_is_known_is_written_out_again() {
        let css = "/* a */ .name { color: gold; letter-spacing: 1px }
            .a, .b { color: rgba(255, 0, 0, 0.5); font-effect: glow(2dp #0ff), outline(1dp black); }
            @keyframes glide { from { color: #f00 } 50% { color: hsl(120, 100%, 50%) } to { color: #f00 } }
            .c { animation: glide 2s linear infinite; }";
        let own = styled("<span class='a b'>Bo</span><b>b</b>&lt;3", css).unwrap();
        assert_eq!(
            own.markup,
            "<span class=\"n7-name\"><span class=\"n7-a n7-b \">Bo</span>\
             <span style=\"font-weight: bold\">b</span>&#60;3</span>"
        );
        assert!(
            own.css
                .contains(".n7-name {color: #ffd700ff; letter-spacing: 1dp; }")
        );
        assert!(own.css.contains(".n7-a, .n7-b {color: #ff000080; "));
        assert!(
            own.css
                .contains("glow(2dp #00ffffff), outline(1dp #000000ff)")
        );
        assert!(
            own.css
                .contains("animation: n7-glide 2s linear-in-out infinite;")
        );
        assert_eq!(
            styled("", "").unwrap().markup,
            "<span class=\"n7-name\">Bob&#60;3</span>"
        );
    }

    #[test]
    fn a_name_can_not_be_faked_or_hidden() {
        for markup in [
            "Bob",
            "Bob&lt;3!",
            "<span>Bob&lt;3",
            "Bob&lt;3</span>",
            "<img src='x'>Bob&lt;3</img>",
            "<span style='color: red'>Bob&lt;3</span>",
            "<span class='a' onclick='x'>Bob&lt;3</span>",
            "<span class='a\" onclick=\"x'>Bob&lt;3</span>",
            "<b><i>Bob&lt;3</b></i>",
            "Bob<3",
            "&bogus;Bob&lt;3",
        ] {
            assert!(styled(markup, "").is_err(), "{markup}");
        }
        for css in [
            ".name { color: rgba(0, 0, 0, 0.4) }",
            ".name { color: #fff7 }",
            ".name { color: transparent }",
            ".name { opacity: 0.4 }",
            ".name { opacity: NaN }",
            ".name { font-size: 90dp }",
            ".name { position: absolute }",
            ".name { decorator: image(x.png) }",
            ".name { font-effect: outline(7dp red) }",
            ".name { font-effect: blur(2dp) }",
            ".name { transform: scale(3) }",
            ".name { transform: translate(99dp, 0) }",
            ".name { letter-spacing: 40dp }",
            ".name { letter-spacing: 3 }",
            "body { color: red }",
            ".name .title { color: red }",
            ".name:hover { color: red }",
            "@import url(https://a.example/a.css);",
            "@media (width: 1px) { .name { color: red } }",
            "@keyframes a { from { color: #ff000010 } }",
            "@keyframes a { from { animation: a 1s } }",
            "@keyframes a { from { color: red } to { color: blue } } .name { animation: a 0.2s infinite }",
            "@keyframes a { 10% { color: red } } .name { animation: a 2s infinite }",
            ".name { animation: other 2s infinite }",
            ".name { color: red",
            "}",
            "é{",
            "/*",
        ] {
            assert!(styled("", css).is_err(), "{css}");
        }
    }
}
