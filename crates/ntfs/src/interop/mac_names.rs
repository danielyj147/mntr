const SWAPPED: [(char, char); 9] =
    [('"', '\u{F020}'), ('*', '\u{F021}'), (':', '\u{F022}'), ('<', '\u{F023}'), ('>', '\u{F024}'), ('?', '\u{F025}'), ('\\', '\u{F026}'), ('|', '\u{F027}'), ('\u{0}', '\u{0}')];
const TRAILING_SPACE: char = '\u{F028}';
const TRAILING_DOT: char = '\u{F029}';

fn swap(c: char) -> char {
    if ('\u{1}'..='\u{1F}').contains(&c) {
        return char::from_u32(0xF000 + c as u32).unwrap();
    }
    if ('\u{F001}'..='\u{F01F}').contains(&c) {
        return char::from_u32(c as u32 - 0xF000).unwrap();
    }
    for (plain, private) in SWAPPED.iter().take(8) {
        if c == *plain {
            return *private;
        }
        if c == *private {
            return *plain;
        }
    }
    c
}

pub fn mac_to_disk(name: &str) -> String {
    let mut out: Vec<char> = name.chars().map(swap).collect();
    if let Some(last) = out.last_mut() {
        *last = match *last {
            ' ' => TRAILING_SPACE,
            '.' if name != "." && name != ".." => TRAILING_DOT,
            other => other,
        };
    }
    out.into_iter().collect()
}

pub fn disk_to_mac(name: &str) -> String {
    let mut out: Vec<char> = name.chars().map(swap).collect();
    if let Some(last) = out.last_mut() {
        *last = match *last {
            TRAILING_SPACE => ' ',
            TRAILING_DOT => '.',
            other => other,
        };
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_apple_driver_observations() {
        assert_eq!(disk_to_mac("q?.txt"), "q\u{F025}.txt");
        assert_eq!(disk_to_mac("pua\u{F025}.txt"), "pua?.txt");
        assert_eq!(disk_to_mac("pua\u{F029}"), "pua.");
        assert_eq!(disk_to_mac("tab\t.txt"), "tab\u{F009}.txt");
        assert_eq!(disk_to_mac("c:.txt"), "c\u{F022}.txt");
        assert_eq!(mac_to_disk("what?.txt"), "what\u{F025}.txt");
        assert_eq!(mac_to_disk("trail."), "trail\u{F029}");
        assert_eq!(mac_to_disk("trail "), "trail\u{F028}");
        assert_eq!(mac_to_disk("plain name.txt"), "plain name.txt");
    }

    #[test]
    fn every_mac_name_round_trips() {
        for name in ["a?b*c:d<e>f\\g|h\"", "x.", "y ", "\u{F025}", "\u{1}\u{1F}", "normal"] {
            assert_eq!(disk_to_mac(&mac_to_disk(name)), name);
        }
    }

    #[test]
    fn disk_names_round_trip_unless_they_end_in_a_literal_dot_or_space() {
        for name in ["a?b*c:d<e>f\\g|h\"", "x\u{F029}", "\u{F025}", "\u{1}\u{1F}", "normal"] {
            assert_eq!(mac_to_disk(&disk_to_mac(name)), name);
        }
        assert_eq!(mac_to_disk(&disk_to_mac("x.")), "x\u{F029}");
    }
}
