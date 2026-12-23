//! A tiny evaluator for the custom properties in `assets/ui/theme.css`.
//!
//! The stylesheet is the single source of truth for every built-in theme, so
//! instead of transcribing ~200 tokens × 14 themes by hand (and drifting), we
//! embed the file and evaluate the cascade CSS would: `:root`, then
//! the derived refresh-token rule for every theme except `default-dark`, then
//! the theme's own `[data-theme="…"]` block. All of these target `<html>`, so
//! `var()` references resolve against the final cascaded values.

use std::collections::HashMap;

/// The canonical design-system stylesheet, embedded at compile time.
pub const THEME_CSS: &str = include_str!("../../../assets/ui/theme.css");

/// A colour in gamma-encoded sRGB, channels 0–255, unpremultiplied alpha 0–1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self::new(0.0, 0.0, 0.0, 0.0);

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_color32(self) -> egui::Color32 {
        let c = |v: f32| v.round().clamp(0.0, 255.0) as u8;
        egui::Color32::from_rgba_unmultiplied(
            c(self.r),
            c(self.g),
            c(self.b),
            (self.a * 255.0).round().clamp(0.0, 255.0) as u8,
        )
    }
}

/// CSS `color-mix(in srgb, a pa%, b pb%)` with premultiplied-alpha
/// interpolation, per CSS Color 5. `pa`/`pb` are percentages; `None` means
/// "omitted" (the complement of the other, or 50/50 when both are omitted).
pub fn color_mix_srgb(a: Rgba, pa: Option<f32>, b: Rgba, pb: Option<f32>) -> Rgba {
    let (p1, p2) = match (pa, pb) {
        (Some(p1), Some(p2)) => (p1, p2),
        (Some(p1), None) => (p1, 100.0 - p1),
        (None, Some(p2)) => (100.0 - p2, p2),
        (None, None) => (50.0, 50.0),
    };
    let sum = p1 + p2;
    if sum <= 0.0 {
        return Rgba::TRANSPARENT;
    }
    // Normalise to fractions summing to 1; a sum under 100% scales alpha.
    let (w1, w2) = (p1 / sum, p2 / sum);
    let alpha_mult = (sum / 100.0).min(1.0);

    let alpha = a.a * w1 + b.a * w2;
    let channel = |c1: f32, c2: f32| {
        if alpha <= 0.0 {
            0.0
        } else {
            (c1 * a.a * w1 + c2 * b.a * w2) / alpha
        }
    };
    Rgba::new(
        channel(a.r, b.r),
        channel(a.g, b.g),
        channel(a.b, b.b),
        alpha * alpha_mult,
    )
}

/// Convenience for the common `color-mix(in srgb, X p%, Y)` shape.
#[cfg(test)]
pub fn mix(a: Rgba, pct: f32, b: Rgba) -> Rgba {
    color_mix_srgb(a, Some(pct), b, None)
}

/// One `selector { … }` rule's custom-property declarations, in source order.
#[derive(Debug, Clone)]
struct Rule {
    selector: String,
    decls: Vec<(String, String)>,
}

/// Parsed stylesheet: just the top-level rules that declare custom properties.
#[derive(Debug, Clone)]
pub struct Stylesheet {
    rules: Vec<Rule>,
}

fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

impl Stylesheet {
    pub fn parse(src: &str) -> Self {
        let src = strip_comments(src);
        let bytes = src.as_bytes();
        let mut rules = Vec::new();
        let mut depth = 0usize;
        let mut sel_start = 0usize;
        let mut body_start = 0usize;
        let mut nested = false;
        for (i, &b) in bytes.iter().enumerate() {
            match b {
                b'{' => {
                    if depth == 0 {
                        body_start = i + 1;
                        nested = false;
                    } else {
                        nested = true;
                    }
                    depth += 1;
                }
                b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        let selector = src[sel_start..body_start - 1].trim().to_string();
                        if !nested && !selector.starts_with('@') {
                            let decls = parse_decls(&src[body_start..i]);
                            if !decls.is_empty() {
                                rules.push(Rule { selector, decls });
                            }
                        }
                        sel_start = i + 1;
                    }
                }
                _ => {}
            }
        }
        Self { rules }
    }

    /// The embedded app stylesheet.
    pub fn embedded() -> Self {
        Self::parse(THEME_CSS)
    }

    /// Every built-in theme id that has its own `[data-theme="…"]` block, plus
    /// `default-dark` (which lives in `:root`).
    #[cfg(test)]
    pub fn theme_ids(&self) -> Vec<String> {
        let mut ids = vec!["default-dark".to_string()];
        for rule in &self.rules {
            if let Some(id) = data_theme_id(&rule.selector)
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        ids
    }

    /// Cascade the custom properties for a built-in theme.
    pub fn cascade(&self, theme_id: &str) -> ThemeVars {
        let mut vars: HashMap<String, String> = HashMap::new();
        for rule in &self.rules {
            let applies = match rule.selector.as_str() {
                ":root" => true,
                s if s.contains(":not([data-theme=\"default-dark\"])") => {
                    theme_id != "default-dark"
                }
                s => data_theme_id(s).is_some_and(|id| id == theme_id),
            };
            if applies {
                for (k, v) in &rule.decls {
                    vars.insert(k.clone(), v.clone());
                }
            }
        }
        ThemeVars { vars }
    }
}

impl Stylesheet {
    /// Cascade for a user theme: the
    /// `default-dark` / `default-light` baseline, the `:root[data-user-theme]`
    /// rules that re-derive refresh tokens from the user's palette, then the
    /// theme's own colours as inline overrides.
    pub fn cascade_user(&self, light: bool, colors: &HashMap<String, String>) -> ThemeVars {
        let base = if light {
            "default-light"
        } else {
            "default-dark"
        };
        let scheme = if light { "light" } else { "dark" };
        let mut vars: HashMap<String, String> = HashMap::new();
        for rule in &self.rules {
            let user_rule = rule.selector.split(',').any(|sel| {
                let sel = sel.trim();
                sel == ":root[data-user-theme]"
                    || sel == format!(":root[data-user-theme=\"{scheme}\"]")
            });
            let applies = user_rule
                || match rule.selector.as_str() {
                    ":root" => true,
                    s if s.contains(":not([data-theme=\"default-dark\"])") => {
                        base != "default-dark"
                    }
                    s => data_theme_id(s).is_some_and(|id| id == base),
                };
            if applies {
                for (k, v) in &rule.decls {
                    vars.insert(k.clone(), v.clone());
                }
            }
        }
        for (k, v) in colors {
            vars.insert(k.trim_start_matches("--").to_string(), v.clone());
        }
        ThemeVars { vars }
    }
}

fn data_theme_id(selector: &str) -> Option<String> {
    let s = selector.trim();
    let rest = s.strip_prefix("[data-theme=\"")?;
    let end = rest.find("\"]")?;
    // Only a bare `[data-theme="x"]` selector — not compound selectors.
    if rest[end + 2..].trim().is_empty() {
        Some(rest[..end].to_string())
    } else {
        None
    }
}

fn parse_decls(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    // Split on `;` at paren depth 0 (values contain commas but never `;`).
    let mut depth = 0i32;
    let mut start = 0usize;
    let bytes = body.as_bytes();
    let mut push = |chunk: &str| {
        let chunk = chunk.trim();
        if let Some(colon) = chunk.find(':') {
            let name = chunk[..colon].trim();
            if let Some(name) = name.strip_prefix("--") {
                let value = chunk[colon + 1..]
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push((name.to_string(), value));
            }
        }
    };
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b';' if depth == 0 => {
                push(&body[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    push(&body[start..]);
    out
}

/// The cascaded custom properties for one theme, with `var()` resolution.
#[derive(Debug, Clone)]
pub struct ThemeVars {
    vars: HashMap<String, String>,
}

impl ThemeVars {
    /// Raw cascaded value (before `var()` substitution).
    pub fn raw(&self, name: &str) -> Option<&str> {
        self.vars.get(name).map(String::as_str)
    }

    #[cfg(test)]
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.vars.keys().map(String::as_str)
    }

    /// Value with every `var(--x[, fallback])` substituted, recursively.
    pub fn resolved(&self, name: &str) -> Option<String> {
        let raw = self.vars.get(name)?;
        Some(self.substitute(raw, 0))
    }

    fn substitute(&self, value: &str, depth: usize) -> String {
        if depth > 16 || !value.contains("var(") {
            return value.to_string();
        }
        let mut out = String::with_capacity(value.len());
        let mut rest = value;
        while let Some(pos) = rest.find("var(") {
            out.push_str(&rest[..pos]);
            let after = &rest[pos + 4..];
            let close = matching_paren(after).unwrap_or(after.len());
            let inner = &after[..close];
            let (name, fallback) = match split_top_level_comma(inner) {
                Some((n, f)) => (n.trim(), Some(f.trim())),
                None => (inner.trim(), None),
            };
            let name = name.trim_start_matches("--");
            let replacement = match self.vars.get(name) {
                Some(v) => self.substitute(v, depth + 1),
                None => fallback
                    .map(|f| self.substitute(f, depth + 1))
                    .unwrap_or_default(),
            };
            out.push_str(&replacement);
            rest = after.get(close + 1..).unwrap_or("");
        }
        out.push_str(rest);
        out
    }

    /// Resolve a token to a colour. Non-colour values (shadows, insets) yield
    /// the first colour they contain.
    pub fn color(&self, name: &str) -> Option<Rgba> {
        let v = self.resolved(name)?;
        parse_color(&v).or_else(|| find_color(&v))
    }

    /// Resolve a `px` length token (e.g. `--radius-md: 6px`).
    pub fn px(&self, name: &str) -> Option<f32> {
        let v = self.resolved(name)?;
        v.trim().strip_suffix("px")?.trim().parse().ok()
    }

    /// Parse a box-shadow token's first layer: (offset_y, blur, colour).
    pub fn shadow(&self, name: &str) -> Option<(f32, f32, Rgba)> {
        let v = self.resolved(name)?;
        let color = find_color(&v)?;
        let lengths: Vec<f32> = v
            .split(|c: char| c.is_whitespace() || c == ',')
            .take_while(|t| !t.starts_with("rgb") && !t.starts_with('#'))
            .filter_map(|t| {
                t.strip_suffix("px")
                    .or(Some(t))
                    .and_then(|n| n.parse().ok())
            })
            .collect();
        let y = lengths.get(1).copied().unwrap_or(0.0);
        let blur = lengths.get(2).copied().unwrap_or(0.0);
        Some((y, blur, color))
    }
}

fn matching_paren(s: &str) -> Option<usize> {
    let mut depth = 1i32;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_top_level_comma(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => return Some((&s[..i], &s[i + 1..])),
            _ => {}
        }
    }
    None
}

fn split_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out
}

/// Find the first colour expression inside a compound value such as
/// `inset 0 1px 0 color-mix(...)` or `0 4px 12px rgba(0, 0, 0, 0.4)`.
pub fn find_color(value: &str) -> Option<Rgba> {
    let candidates = ["color-mix(", "rgba(", "rgb(", "#"];
    let start = candidates.iter().filter_map(|c| value.find(c)).min()?;
    let tail = &value[start..];
    let end = if tail.starts_with('#') {
        tail.find(|c: char| !c.is_ascii_hexdigit() && c != '#')
            .unwrap_or(tail.len())
    } else {
        let open = tail.find('(')?;
        open + 1 + matching_paren(&tail[open + 1..])? + 1
    };
    parse_color(&tail[..end])
}

/// Parse a single CSS colour expression.
pub fn parse_color(value: &str) -> Option<Rgba> {
    let v = value.trim();
    match v {
        "transparent" => return Some(Rgba::TRANSPARENT),
        "white" => return Some(Rgba::new(255.0, 255.0, 255.0, 1.0)),
        "black" => return Some(Rgba::new(0.0, 0.0, 0.0, 1.0)),
        _ => {}
    }
    if let Some(hex) = v.strip_prefix('#') {
        return parse_hex(hex);
    }
    if let Some(inner) = v
        .strip_prefix("color-mix(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let args = split_args(inner);
        if args.len() != 3 || args[0] != "in srgb" {
            return None;
        }
        let (a, pa) = parse_mix_stop(args[1])?;
        let (b, pb) = parse_mix_stop(args[2])?;
        return Some(color_mix_srgb(a, pa, b, pb));
    }
    let inner = v
        .strip_prefix("rgba(")
        .or_else(|| v.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner
        .split([',', ' ', '/'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 3 {
        return None;
    }
    let num = |s: &str| -> Option<f32> {
        if let Some(p) = s.strip_suffix('%') {
            p.parse::<f32>().ok().map(|n| n * 2.55)
        } else {
            s.parse().ok()
        }
    };
    let alpha = match parts.get(3) {
        Some(s) => match s.strip_suffix('%') {
            Some(p) => p.parse::<f32>().ok()? / 100.0,
            None => s.parse().ok()?,
        },
        None => 1.0,
    };
    Some(Rgba::new(
        num(parts[0])?,
        num(parts[1])?,
        num(parts[2])?,
        alpha,
    ))
}

fn parse_mix_stop(stop: &str) -> Option<(Rgba, Option<f32>)> {
    let stop = stop.trim();
    // The percentage, if any, is the last whitespace-separated token.
    if let Some(idx) = stop.rfind(char::is_whitespace) {
        let (color_part, pct_part) = (stop[..idx].trim(), stop[idx..].trim());
        if let Some(p) = pct_part.strip_suffix('%')
            && let Ok(p) = p.parse::<f32>()
        {
            return Some((parse_color(color_part)?, Some(p)));
        }
    }
    Some((parse_color(stop)?, None))
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    let digit = |i: usize| u8::from_str_radix(hex.get(i..i + 1)?, 16).ok();
    let pair = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    match hex.len() {
        3 | 4 => {
            let r = digit(0)? * 17;
            let g = digit(1)? * 17;
            let b = digit(2)? * 17;
            let a = if hex.len() == 4 { digit(3)? * 17 } else { 255 };
            Some(Rgba::new(r as f32, g as f32, b as f32, a as f32 / 255.0))
        }
        6 | 8 => {
            let a = if hex.len() == 8 { pair(6)? } else { 255 };
            Some(Rgba::new(
                pair(0)? as f32,
                pair(2)? as f32,
                pair(4)? as f32,
                a as f32 / 255.0,
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Rgba {
        parse_color(s).unwrap()
    }

    #[test]
    fn parses_hex_rgb_rgba() {
        assert_eq!(hex("#333"), Rgba::new(51.0, 51.0, 51.0, 1.0));
        assert_eq!(hex("#e07850"), Rgba::new(224.0, 120.0, 80.0, 1.0));
        assert_eq!(hex("rgb(10, 14, 22)"), Rgba::new(10.0, 14.0, 22.0, 1.0));
        let c = hex("rgba(240, 235, 229, 0.06)");
        assert_eq!((c.r, c.g, c.b), (240.0, 235.0, 229.0));
        assert!((c.a - 0.06).abs() < 1e-6);
        assert_eq!(hex("transparent").a, 0.0);
    }

    #[test]
    fn color_mix_with_transparent_is_alpha() {
        let c = hex("color-mix(in srgb, #e07850 8%, transparent)");
        assert!(
            (c.r - 224.0).abs() < 1e-3 && (c.g - 120.0).abs() < 1e-3 && (c.b - 80.0).abs() < 1e-3
        );
        assert_eq!(
            c.to_color32(),
            egui::Color32::from_rgba_unmultiplied(224, 120, 80, 20)
        );
        assert!((c.a - 0.08).abs() < 1e-6);
    }

    #[test]
    fn color_mix_opaque_is_linear_blend() {
        // 95% #26221f + 5% #f0ebe5 → (0.95*38+0.05*240, …)
        let c = hex("color-mix(in srgb, #26221f 95%, #f0ebe5)");
        assert!((c.r - (0.95 * 38.0 + 0.05 * 240.0)).abs() < 1e-3);
        assert!((c.g - (0.95 * 34.0 + 0.05 * 235.0)).abs() < 1e-3);
        assert!((c.b - (0.95 * 31.0 + 0.05 * 229.0)).abs() < 1e-3);
        assert_eq!(c.a, 1.0);
    }

    #[test]
    fn color_mix_premultiplies_alpha() {
        let a = Rgba::new(255.0, 0.0, 0.0, 1.0);
        let b = Rgba::new(0.0, 0.0, 255.0, 0.0);
        let c = color_mix_srgb(a, Some(50.0), b, None);
        // Transparent contributes no colour, only reduces alpha.
        assert_eq!((c.r, c.b), (255.0, 0.0));
        assert!((c.a - 0.5).abs() < 1e-6);
    }

    #[test]
    fn color_mix_sum_under_100_scales_alpha() {
        let a = Rgba::new(255.0, 255.0, 255.0, 1.0);
        let c = color_mix_srgb(a, Some(20.0), a, Some(20.0));
        assert!((c.a - 0.4).abs() < 1e-6);
    }

    #[test]
    fn finds_color_in_shadow_values() {
        let c = find_color("inset 0 1px 0 rgba(255, 255, 255, 0.6)").unwrap();
        assert_eq!(c.r, 255.0);
        assert!((c.a - 0.6).abs() < 1e-6);
    }

    #[test]
    fn embedded_sheet_has_all_fourteen_themes() {
        let sheet = Stylesheet::embedded();
        let ids = sheet.theme_ids();
        for id in [
            "default-dark",
            "default-light",
            "jellybeans",
            "high-contrast",
            "rose-pine",
            "rose-pine-moon",
            "rose-pine-dawn",
            "solarized-dark",
            "solarized-light",
            "brink",
            "jellybeans-muted",
            "midnight-blue",
            "warm-ember",
            "sidekick",
        ] {
            assert!(ids.iter().any(|i| i == id), "missing theme {id}");
        }
        assert_eq!(ids.len(), 14);
    }

    #[test]
    fn default_dark_literals_resolve_verbatim() {
        let vars = Stylesheet::embedded().cascade("default-dark");
        assert_eq!(vars.color("app-bg"), Some(hex("#1c1815")));
        assert_eq!(vars.color("surface-raised"), Some(hex("#2f2924")));
        assert_eq!(vars.color("accent-text"), Some(hex("#f0956e")));
        // --status-idle is var(--text-dim).
        assert_eq!(vars.color("status-idle"), Some(hex("#908880")));
        assert_eq!(vars.px("workspace-header-h"), Some(54.0));
        assert_eq!(vars.px("tab-bar-h"), Some(39.0));
        assert_eq!(vars.px("sidebar-width"), Some(260.0));
    }

    #[test]
    fn derived_tokens_reresolve_per_theme() {
        let vars = Stylesheet::embedded().cascade("jellybeans");
        // --surface-raised: color-mix(in srgb, var(--sidebar-bg) 95%, var(--text-primary))
        let expected = mix(hex("#1c1c1c"), 95.0, hex("#e8e8d3"));
        assert_eq!(vars.color("surface-raised"), Some(expected));
        // Inherited, var()-derived: --status-idle follows the theme's text-dim.
        assert_eq!(vars.color("status-idle"), Some(hex("#848484")));
        // Scrollbar thumb hover uses rgba(var(--accent-primary-rgb), 0.25).
        let thumb = vars.color("scrollbar-thumb-hover").unwrap();
        assert_eq!((thumb.r, thumb.g, thumb.b), (129.0, 151.0, 191.0));
    }

    #[test]
    fn light_theme_block_wins_over_derived_rule() {
        let vars = Stylesheet::embedded().cascade("default-light");
        assert_eq!(vars.color("surface-raised"), Some(hex("#ffffff")));
        assert_eq!(vars.raw("color-scheme"), Some("light"));
        let dawn = Stylesheet::embedded().cascade("rose-pine-dawn");
        let expected = mix(hex("#faf4ed"), 40.0, hex("#ffffff"));
        assert_eq!(dawn.color("surface-raised"), Some(expected));
    }

    #[test]
    fn every_color_token_resolves_in_every_theme() {
        let sheet = Stylesheet::embedded();
        let root = sheet.cascade("default-dark");
        let color_tokens: Vec<String> = root
            .names()
            .filter(|n| root.resolved(n).is_some_and(|v| parse_color(&v).is_some()))
            .map(str::to_string)
            .collect();
        assert!(
            color_tokens.len() > 100,
            "only {} colour tokens",
            color_tokens.len()
        );
        for id in sheet.theme_ids() {
            let vars = sheet.cascade(&id);
            for name in &color_tokens {
                assert!(
                    vars.color(name).is_some(),
                    "{id}: --{name} failed to resolve"
                );
            }
        }
    }
}
