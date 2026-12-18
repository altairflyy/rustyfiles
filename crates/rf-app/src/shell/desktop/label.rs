//! An icon's label: at most two lines, centred under the icon. Pure; the width of a piece of text is a parameter (the view passes
//! the font's real measure, the tests a fixed one).
//!
//! RULES. A name that fits on one line stays on one line. Otherwise the first line ends at the last place where a name can be broken
//! (after a space, `-`, `_`, `.`, `(`, `[`, `,`) that still fits; a name with no such place, or whose first piece would be tiny, is
//! cut where the text no longer fits. A no-break space is not a place to break (Windows' own names use it: the Turkish Recycle
//! Bin is "Geri Dönüşüm Kutusu" with one after "Geri", and Explorer shows "Geri Dönüşü" / "m Kutusu"). Compared with Explorer on a
//! real desktop, a name of several words breaks between words there too ("Ultimate" / "Vocal R..."), and a rule tried here that
//! filled the first line whenever that showed the whole name ("Ultimate Voc" / "al Remover") was taken out again: it read worse.
//! The second line is what is left. When that does not fit either, its MIDDLE goes: the start and
//! the end of the line stay and an ellipsis stands between them, because the end of a file name is the part that tells files apart
//! (the extension, a number, a version). The end kept is the extension and the three graphemes before it, or the last four
//! graphemes of a name without one. Cuts always fall between extended grapheme clusters.

use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lines {
    pub first: String,
    pub second: Option<String>,
}

impl Lines {
    pub fn count(&self) -> usize {
        1 + usize::from(self.second.is_some())
    }
}

const ELLIPSIS: char = '…';

fn breaks_after(c: char) -> bool {
    matches!(c, ' ' | '-' | '_' | '.' | '(' | '[' | ',' | '+' | '&')
}

// Do not trim a space out of a cluster that also carries a visible combining mark.
fn trim_label_start(s: &str) -> &str {
    if !s.starts_with(char::is_whitespace) {
        return s;
    }
    let first = s.grapheme_indices(true).find(|(_, g)| !g.chars().all(char::is_whitespace));
    &s[first.map_or(s.len(), |(i, _)| i)..]
}

fn trim_label_end(s: &str) -> &str {
    if !s.ends_with(char::is_whitespace) {
        return s;
    }
    let last = s.grapheme_indices(true).rev().find(|(_, g)| !g.chars().all(char::is_whitespace));
    &s[..last.map_or(0, |(i, g)| i + g.len())]
}

fn grapheme_ends(s: &str) -> Vec<usize> {
    std::iter::once(0).chain(s.grapheme_indices(true).map(|(i, g)| i + g.len())).collect()
}

/// The last candidate that fits; measurements grow with each added grapheme.
fn last_fit(n: usize, fits: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

fn trailing_ellipsis(text: &str, max_w: f32, measure: &dyn Fn(&str) -> f32) -> String {
    if measure("…") > max_w {
        return String::new();
    }
    let ends = grapheme_ends(text);
    let h = last_fit(ends.len() - 1, |h| measure(&format!("{}{ELLIPSIS}", &text[..ends[h]])) <= max_w);
    format!("{}{ELLIPSIS}", trim_label_end(&text[..ends[h]]))
}

/// `text` with its middle replaced by an ellipsis so that it fits `max_w`, keeping the end described at the top of the file.
pub fn middle_ellipsis(text: &str, max_w: f32, measure: &dyn Fn(&str) -> f32) -> String {
    if measure(text) <= max_w {
        return text.to_string();
    }
    let ends = grapheme_ends(text);
    let n = ends.len() - 1;
    if n == 0 {
        return String::new();
    }
    let tail_clusters = match text.rfind('.') {
        Some(dot) if dot > 0 && text[dot..].graphemes(true).count() <= 9 => text[dot..].graphemes(true).count() + 3,
        _ => 4,
    };
    let mut tail_n = tail_clusters.min(n.saturating_sub(1)).max(1);
    loop {
        let tail = &text[ends[n - tail_n]..];
        let fits = |head_n: usize| measure(&format!("{}{ELLIPSIS}{tail}", &text[..ends[head_n]])) <= max_w;
        if tail_n < n && fits(1) {
            let len = ends[last_fit(n - tail_n, fits)];
            return format!("{}{ELLIPSIS}{tail}", trim_label_end(&text[..len]));
        }
        if tail_n == 1 {
            if fits(0) {
                return format!("{ELLIPSIS}{tail}");
            }
            return trailing_ellipsis(text, max_w, measure);
        }
        tail_n -= 1;
    }
}

pub fn wrap(text: &str, max_w: f32, measure: &dyn Fn(&str) -> f32) -> Lines {
    let text = trim_label_end(trim_label_start(text));
    if text.is_empty() || measure(text) <= max_w {
        return Lines { first: text.to_string(), second: None };
    }
    let ends = grapheme_ends(text);
    let fit = last_fit(ends.len() - 1, |h| measure(&text[..ends[h]]) <= max_w);
    let (cut, first) = if fit == 0 {
        // Consume a cluster we cannot draw so that any remaining text can still go on the second line.
        (ends[1], trailing_ellipsis(&text[..ends[1]], max_w, measure))
    } else {
        // Take the last allowed break in what fits unless that would leave a sliver of text.
        let allowed = |p: usize| {
            p < text.len() && (text[..p].chars().next_back().is_some_and(breaks_after) || text[p..].starts_with(' '))
        };
        let cut = ends[1..=fit].iter().copied().rev()
            .find(|&p| allowed(p)).filter(|&p| measure(trim_label_end(&text[..p])) * 3.0 >= max_w).unwrap_or(ends[fit]);
        (cut, trim_label_end(&text[..cut]).to_string())
    };
    let rest = trim_label_start(&text[cut..]);
    if rest.is_empty() {
        return Lines { first, second: None };
    }
    Lines { first, second: Some(middle_ellipsis(rest, max_w, measure)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is one unit wide.
    fn unit(s: &str) -> f32 {
        s.chars().count() as f32
    }
    /// 'i', 'l', '.', ' ' are half a unit, 'W' and 'M' one and a half, the rest one.
    fn varied(s: &str) -> f32 {
        s.chars().map(|c| if "il. ".contains(c) { 0.5 } else if "WM".contains(c) { 1.5 } else { 1.0 }).sum()
    }

    #[test]
    fn a_no_break_space_is_not_a_place_to_break() {
        // 11 units a line. Windows' own name of the Turkish Recycle Bin has a no-break space after "Geri": the first line is filled,
        // as on Explorer's desktop
        let l = wrap("Geri\u{a0}Dönüşüm Kutusu", 11.0, &unit);
        assert_eq!((l.first.as_str(), l.second.as_deref()), ("Geri\u{a0}Dönüşü", Some("m Kutusu")));
        // with an ordinary space the words stay whole and the second line loses its middle
        let l = wrap("Geri Dönüşüm Kutusu", 11.0, &unit);
        assert_eq!(l.first, "Geri");
        assert!(l.second.as_deref().is_some_and(|s| s.contains('…') && unit(s) <= 11.0), "{l:?}");
        // several words: between words, like Explorer
        let l = wrap("Ultimate Vocal Remover", 11.0, &unit);
        assert_eq!(l.first, "Ultimate");
        let l = wrap("Google Chrome", 11.0, &unit);
        assert_eq!((l.first.as_str(), l.second.as_deref()), ("Google", Some("Chrome")));
    }

    #[test]
    fn a_short_name_is_one_line() {
        assert_eq!(wrap("Notes.txt", 10.0, &unit), Lines { first: "Notes.txt".into(), second: None });
        assert_eq!(wrap("  padded  ", 10.0, &unit).first, "padded");
        assert_eq!(wrap("", 10.0, &unit), Lines { first: String::new(), second: None });
    }

    #[test]
    fn a_long_name_breaks_at_a_space_and_the_second_line_is_the_rest() {
        let l = wrap("Quarterly report final", 12.0, &unit);
        assert_eq!(l.first, "Quarterly");
        assert_eq!(l.second.as_deref(), Some("report final"));
        assert_eq!(l.count(), 2);
        // the space is not shown at the end of the first or the start of the second line
        let l = wrap("aaaaaaaaaa bbbbbbbbbb", 10.0, &unit);
        assert_eq!((l.first.as_str(), l.second.as_deref()), ("aaaaaaaaaa", Some("bbbbbbbbbb")));
    }

    #[test]
    fn a_name_without_a_break_is_cut_where_it_stops_fitting() {
        let l = wrap("abcdefghijklmnopqrstuvwxyz", 10.0, &unit);
        assert_eq!(l.first, "abcdefghij");
        // 16 characters left do not fit in 10: the middle goes, the end stays
        let second = l.second.unwrap();
        assert!(unit(&second) <= 10.0, "{second}");
        assert!(second.contains('…') && second.ends_with("wxyz"), "{second}");
        assert!(second.starts_with('k'), "{second}");
    }

    #[test]
    fn the_extension_and_a_few_characters_before_it_stay_visible() {
        let l = wrap("2026-11-12 holiday photos from the coast (final edit v3).jpeg", 20.0, &unit);
        let second = l.second.unwrap();
        assert!(unit(&second) <= 20.0, "{second}");
        assert!(second.ends_with("v3).jpeg") || second.ends_with("3).jpeg"), "{second}");
        assert!(second.contains('…'));
        // the first line is whole words or a clean cut, never longer than the width
        assert!(unit(&l.first) <= 20.0, "{}", l.first);
    }

    #[test]
    fn a_very_narrow_label_still_gives_something_that_fits() {
        for w in [1.0f32, 2.0, 3.0, 5.0] {
            let l = wrap("some_long_file_name.final.tar.gz", w, &unit);
            assert!(unit(&l.first) <= w.max(1.0), "{w}: {}", l.first);
            if let Some(s) = &l.second {
                assert!(unit(s) <= w.max(1.0) + 1.0, "{w}: {s}"); // an ellipsis and one character is the least there is
            }
        }
    }

    #[test]
    fn it_works_with_characters_of_different_widths_and_multibyte_text() {
        let l = wrap("WWWWWWWWWW iiiiiiiiii", 8.0, &varied);
        assert!(varied(&l.first) <= 8.0, "{}", l.first);
        let l = wrap("Çok uzun bir Türkçe dosya adı örneği.docx", 12.0, &unit);
        assert!(unit(&l.first) <= 12.0);
        let second = l.second.unwrap();
        assert!(unit(&second) <= 12.0 && second.ends_with(".docx"), "{second}");
        // multibyte characters are never cut in the middle
        let l = wrap("ğüşiöçĞÜŞİÖÇğüşiöçĞÜŞİÖÇ", 7.0, &unit);
        assert_eq!(l.first.chars().count(), 7);
    }

    #[test]
    fn the_middle_ellipsis_alone() {
        assert_eq!(middle_ellipsis("short.txt", 20.0, &unit), "short.txt");
        let m = middle_ellipsis("abcdefghijklmnopqrstuvwxyz.txt", 12.0, &unit);
        assert!(unit(&m) <= 12.0 && m.ends_with("xyz.txt") && m.starts_with("abc"), "{m}");
        // a name that is nothing but a long extension-less run keeps its last four characters
        let m = middle_ellipsis("abcdefghijklmnopqrstuvwxyz", 9.0, &unit);
        assert_eq!(unit(&m), 9.0);
        assert!(m.ends_with("wxyz"), "{m}");
    }

    #[test]
    fn decomposed_letters_do_not_split_across_lines() {
        let l = wrap("cafe\u{301} ou thé", 4.0, &unit);
        assert_eq!((l.first.as_str(), l.second.as_deref()), ("caf", Some("e\u{301}…é")));
    }

    #[test]
    fn zwj_emoji_remain_whole_at_an_ellipsized_end() {
        let l = wrap("start abcdefghi👩\u{200d}💻zq", 7.0, &unit);
        assert_eq!(l.first, "start");
        let second = l.second.unwrap();
        assert_eq!(&second, "a…👩\u{200d}💻zq");
        assert!(unit(&second) <= 7.0, "{second}");
    }

    #[test]
    fn an_oversized_cluster_never_overflows_or_leaves_pieces() {
        for w in [0.0, 1.0, 2.0] {
            let l = wrap("👩\u{200d}💻", w, &unit);
            assert_eq!(l.first, if w == 0.0 { "" } else { "…" });
            assert_eq!(l.second, None);
            assert!(unit(&l.first) <= w);
        }
        let l = wrap("👩\u{200d}💻.txt", 2.0, &unit);
        assert_eq!((l.first.as_str(), l.second.as_deref()), ("…", Some("…t")));
    }

    #[test]
    fn trimming_does_not_remove_the_space_under_a_combining_mark() {
        let name = " \u{301}a  ";
        assert_eq!(wrap(name, 10.0, &unit).first, " \u{301}a");
        assert_eq!(wrap("abc \u{301}z", 3.0, &unit).second.as_deref(), Some(" \u{301}z"));
    }
}
