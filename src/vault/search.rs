/// Fast, diacritic-insensitive fuzzy scorer inspired by Giấy UI's `matches()`.
/// Returns `Some(score)` where higher scores indicate better matches.
pub fn fuzzy_score(haystack: &str, query: &str) -> Option<i32> {
    let q = fold_str(query.trim());
    if q.is_empty() {
        return Some(0);
    }

    let h = fold_str(haystack);
    if h == q {
        return Some(10_000);
    }
    if h.starts_with(&q) {
        return Some(5_000 - (h.len() as i32));
    }
    if let Some(pos) = h.find(&q) {
        let boundary_bonus = if pos == 0
            || h.as_bytes()
                .get(pos.saturating_sub(1))
                .is_some_and(|b| matches!(b, b'/' | b' ' | b'-' | b'_' | b'.'))
        {
            400
        } else {
            0
        };
        return Some(2_500 + boundary_bonus - (pos as i32 * 4) - (h.len() as i32));
    }

    // Subsequence fuzzy match
    let q_chars: Vec<char> = q.chars().collect();
    let mut qi = 0usize;
    let mut score = 500i32;
    let mut streak = 0i32;
    let mut prev_sep = true;

    for (idx, hc) in h.chars().enumerate() {
        if qi < q_chars.len() && hc == q_chars[qi] {
            qi += 1;
            streak += 1;
            score += 20 + streak * 12;
            if prev_sep {
                score += 35;
            }
            if idx < 16 {
                score += 16 - idx as i32;
            }
        } else {
            streak = 0;
        }
        prev_sep = matches!(hc, '/' | ' ' | '-' | '_' | '.');
    }

    if qi == q_chars.len() {
        Some(score - h.len() as i32)
    } else {
        None
    }
}

/// Lowercases and folds common Latin / Vietnamese diacritics (both NFC and macOS NFD)
/// into base ASCII letters so searching works effortlessly with or without accents.
pub fn fold_str(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if is_combining_diacritic(ch) {
            continue;
        }
        for lc in ch.to_lowercase() {
            if !is_combining_diacritic(lc) {
                out.push(fold_char(lc));
            }
        }
    }
    out
}

fn is_combining_diacritic(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036f}'
            | '\u{1ab0}'..='\u{1aff}'
            | '\u{1dc0}'..='\u{1dff}'
            | '\u{fe20}'..='\u{fe2f}'
    )
}

fn fold_char(c: char) -> char {
    match c {
        'à' | 'á' | 'ạ' | 'ả' | 'ã' | 'â' | 'ầ' | 'ấ' | 'ậ' | 'ẩ' | 'ẫ' | 'ă' | 'ằ' | 'ắ' | 'ặ'
        | 'ẳ' | 'ẵ' | 'ä' | 'å' => 'a',
        'è' | 'é' | 'ẹ' | 'ẻ' | 'ẽ' | 'ê' | 'ề' | 'ế' | 'ệ' | 'ể' | 'ễ' | 'ë' => 'e',
        'ì' | 'í' | 'ị' | 'ỉ' | 'ĩ' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ọ' | 'ỏ' | 'õ' | 'ô' | 'ồ' | 'ố' | 'ộ' | 'ổ' | 'ỗ' | 'ơ' | 'ờ' | 'ớ' | 'ợ'
        | 'ở' | 'ỡ' | 'ö' | 'ø' => 'o',
        'ù' | 'ú' | 'ụ' | 'ủ' | 'ũ' | 'ư' | 'ừ' | 'ứ' | 'ự' | 'ử' | 'ữ' | 'û' | 'ü' => 'u',
        'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ' | 'ÿ' => 'y',
        'đ' => 'd',
        'ñ' => 'n',
        'ç' => 'c',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_prefix_over_substring_over_fuzzy() {
        let exact = fuzzy_score("Paper Rules", "paper rules").unwrap();
        let prefix = fuzzy_score("Paper Rules", "paper").unwrap();
        let sub = fuzzy_score("Design/Paper Rules.md", "paper").unwrap();
        let fuzz = fuzzy_score("Design/Paper Rules.md", "dpr").unwrap();
        assert!(exact > prefix);
        assert!(prefix > sub);
        assert!(sub > fuzz);
    }

    #[test]
    fn supports_vietnamese_diacritic_folding() {
        assert!(fuzzy_score("Giấy UI/Bảng giá.md", "giay bang gia").is_some());
        assert!(fuzzy_score("Đồ án", "do an").is_some());
        // macOS APFS often stores filenames in NFD decomposed form
        let nfd_name = "Gia\u{0302}\u{0301}y UI/Ba\u{0306}\u{0309}ng gia\u{0301}.md";
        assert!(fuzzy_score(nfd_name, "giay bang gia").is_some());
    }
}
