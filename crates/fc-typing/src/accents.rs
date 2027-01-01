//! Dấu tiếng Bồ Đào Nha trên bàn phím Mỹ: gõ dấu rồi gõ chữ, ví dụ `~a` thành ã, `'c` thành ç. Gõ dấu hai lần để lấy chính nó.

use crate::compose::Compose;

const TABLE: [(char, &str, &str); 5] = [('\'', "aeiouyc", "áéíóúýç"), ('`', "aeiou", "àèìòù"), ('^', "aeiou", "âêîôû"), ('~', "aon", "ãõñ"), ('"', "aeiou", "äëïöü")];

fn composed(accent: char, letter: char) -> Option<char> {
    let (_, from, to) = TABLE.iter().find(|(a, _, _)| *a == accent)?;
    let found = to.chars().nth(from.find(letter.to_ascii_lowercase())?)?;
    Some(if letter.is_ascii_uppercase() { found.to_uppercase().next()? } else { found })
}

#[derive(Clone, Debug, Default)]
pub struct Word {
    text: Vec<char>,
    /// Chữ cuối là một dấu đang chờ chữ cái.
    waiting: bool,
}

impl Compose for Word {
    fn push(&mut self, c: char) -> bool {
        let accent = TABLE.iter().any(|(a, _, _)| *a == c);
        if !accent && !c.is_alphabetic() {
            return false;
        }
        let last = self.text.last().copied().filter(|_| std::mem::take(&mut self.waiting));
        match last {
            // Gõ hai lần: còn một dấu, và nó không ghép với chữ sau nữa.
            Some(last) if last == c => return true,
            Some(last) => {
                if let Some(letter) = composed(last, c) {
                    self.text.pop();
                    self.text.push(letter);
                    return true;
                }
            }
            None => {}
        }
        self.text.push(c);
        self.waiting = accent;
        true
    }

    fn text(&self) -> String {
        self.text.iter().collect()
    }

    fn backspace(&mut self) {
        self.text.pop();
        self.waiting = false;
    }

    fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        for (keys, expected) in [("voc^e", "você"), ("n~ao", "não"), ("caf'e", "café"), ("cora'c~ao", "coração"), ("'Agua", "Água"), ("d''agua", "d'agua"), ("d'''agua", "d'água"), ("`as", "às"), ("~", "~"), ("~b", "~b"), ("'CC", "ÇC")] {
            let mut word = Word::default();
            keys.chars().for_each(|c| assert!(word.push(c)));
            assert_eq!(word.text(), expected, "{keys}");
        }
        assert!(!Word::default().push(' ') && !Word::default().push('1'));
    }
}
