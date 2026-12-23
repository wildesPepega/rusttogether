use rand::{Rng, RngExt};

/// Longest name (characters), so that every row of the guest list looks the same.
pub const MAX_NAME: usize = 20;

const ADJECTIVES: &[&str] = &[
    "Flink", "Schlau", "Mutig", "Wild", "Frech", "Stolz", "Wach", "Klug", "Kühn", "Flott",
    "Bunt", "Sanft", "Heiter", "Munter", "Lustig", "Fröhlich", "Tapfer", "Gemütlich", "Neugierig",
    "Verträumt", "Flauschig", "Schnell", "Witzig", "Listig", "Eifrig", "Ruhig", "Wendig",
    "Fleißig", "Lässig", "Gelassen", "Glücklich", "Sportlich", "Freundlich", "Zahm",
];

const ANIMALS: &[(&str, Gender)] = &[
    ("Otter", Gender::M), ("Fuchs", Gender::M), ("Igel", Gender::M), ("Dachs", Gender::M),
    ("Biber", Gender::M), ("Luchs", Gender::M), ("Wolf", Gender::M), ("Bär", Gender::M),
    ("Hase", Gender::M), ("Pinguin", Gender::M), ("Adler", Gender::M), ("Falke", Gender::M),
    ("Waschbär", Gender::M), ("Elch", Gender::M), ("Hamster", Gender::M), ("Panda", Gender::M),
    ("Koala", Gender::M), ("Tiger", Gender::M), ("Delfin", Gender::M), ("Rabe", Gender::M),
    ("Katze", Gender::F), ("Eule", Gender::F), ("Robbe", Gender::F), ("Ente", Gender::F),
    ("Gans", Gender::F), ("Möwe", Gender::F), ("Giraffe", Gender::F), ("Schildkröte", Gender::F),
    ("Krähe", Gender::F), ("Maus", Gender::F), ("Gazelle", Gender::F), ("Libelle", Gender::F),
    ("Hummel", Gender::F),
    ("Reh", Gender::N), ("Eichhörnchen", Gender::N), ("Faultier", Gender::N),
    ("Erdmännchen", Gender::N), ("Pony", Gender::N), ("Lama", Gender::N), ("Zebra", Gender::N),
    ("Känguru", Gender::N), ("Nashorn", Gender::N), ("Wiesel", Gender::N),
    ("Murmeltier", Gender::N), ("Alpaka", Gender::N),
];

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum NameError {
    #[error("Bitte gib einen Namen ein.")]
    Empty,
    #[error("Der Name darf höchstens 20 Zeichen lang sein.")]
    TooLong,
    #[error("Der Name enthält ungültige Zeichen.")]
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Gender {
    M,
    F,
    N,
}

#[cfg(test)]
pub(crate) fn animal_gender(a: &str) -> Option<Gender> {
    ANIMALS.iter().find(|(n, _)| *n == a).map(|(_, g)| *g)
}

/// German "Adjektiv Tier NN" with the adjective inflected for the animal's gender, within the limit.
pub fn random_name<R: Rng + ?Sized>(rng: &mut R) -> String {
    loop {
        let name = any_random_name(rng);
        if name.chars().count() <= MAX_NAME {
            return name;
        }
    }
}

fn any_random_name<R: Rng + ?Sized>(rng: &mut R) -> String {
    let adj = ADJECTIVES[rng.random_range(0..ADJECTIVES.len())];
    let (animal, gender) = ANIMALS[rng.random_range(0..ANIMALS.len())];
    let ending = match gender {
        Gender::M => "er",
        Gender::F => "e",
        Gender::N => "es",
    };
    let n: u32 = rng.random_range(10..=99);
    format!("{adj}{ending} {animal} {n}")
}

fn forbidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Trims, collapses whitespace runs, enforces 1..=MAX_NAME characters without control/bidi characters.
pub fn validate_name(raw: &str) -> Result<String, NameError> {
    if raw.chars().any(|c| forbidden(c) && !c.is_whitespace()) {
        return Err(NameError::Invalid);
    }
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > MAX_NAME {
        return Err(NameError::TooLong);
    }
    Ok(name)
}

fn cut(name: &str, max: usize) -> String {
    name.chars().take(max).collect::<String>().trim_end().to_string()
}

/// Like [`validate_name`], but a name that is too long (Discord allows more) is cut.
pub fn shorten_name(raw: &str) -> Result<String, NameError> {
    match validate_name(raw) {
        Err(NameError::TooLong) => validate_name(&cut(&raw.split_whitespace().collect::<Vec<_>>().join(" "), MAX_NAME)),
        r => r,
    }
}

/// Appends " (n)" until the name is unique among `taken` (case-insensitive), within the limit.
pub fn dedupe_name(name: &str, taken: &[&str]) -> String {
    let is_taken = |n: &str| taken.iter().any(|t| t.to_lowercase() == n.to_lowercase());
    if !is_taken(name) {
        return name.to_string();
    }
    (2..)
        .map(|i| {
            let n = format!(" ({i})");
            cut(name, MAX_NAME - n.len()) + &n
        })
        .find(|n| !is_taken(n))
        .expect("infinite iterator")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape_ok(n: &str) -> bool {
        let parts: Vec<&str> = n.split(' ').collect();
        if parts.len() != 3 {
            return false;
        }
        let word = |w: &str| {
            let mut c = w.chars();
            matches!(c.next(), Some(f) if f.is_uppercase())
                && c.clone().count() > 0
                && c.all(|ch| ch.is_lowercase())
        };
        let num_ok = parts[2].len() == 2
            && parts[2].chars().all(|c| c.is_ascii_digit())
            && !parts[2].starts_with('0');
        word(parts[0]) && word(parts[1]) && num_ok
    }

    #[test]
    fn random_name_shape() {
        let mut rng = rand::rng();
        for _ in 0..1000 {
            let n = random_name(&mut rng);
            assert!(validate_name(&n).is_ok(), "{n}");
            assert!(shape_ok(&n), "{n}");
        }
    }

    #[test]
    fn random_name_gender_agreement() {
        // every generated adjective ending must match the animal's gender
        let mut rng = rand::rng();
        for _ in 0..500 {
            let n = random_name(&mut rng);
            let parts: Vec<&str> = n.split(' ').collect();
            let g = super::animal_gender(parts[1]).expect("known animal");
            let ending = match g {
                super::Gender::M => "er",
                super::Gender::F => "e",
                super::Gender::N => "es",
            };
            assert!(parts[0].ends_with(ending), "{n}");
        }
    }

    #[test]
    fn validate_rules() {
        assert_eq!(validate_name("  Anna  "), Ok("Anna".into()));
        assert_eq!(validate_name("A  B"), Ok("A B".into()));
        assert_eq!(validate_name(""), Err(NameError::Empty));
        assert_eq!(validate_name("   "), Err(NameError::Empty));
        assert_eq!(validate_name(&"x".repeat(21)), Err(NameError::TooLong));
        assert_eq!(validate_name("a\u{0007}"), Err(NameError::Invalid));
        assert_eq!(validate_name("a\u{202e}b"), Err(NameError::Invalid));
        assert!(validate_name(&"ä".repeat(20)).is_ok());
    }

    #[test]
    fn long_discord_names_are_shortened() {
        assert_eq!(shorten_name("Der sehr lange Name von Anna").as_deref(), Ok("Der sehr lange Name"));
        assert_eq!(shorten_name(&"ä".repeat(32)), Ok("ä".repeat(20)));
        assert_eq!(shorten_name("Anna"), Ok("Anna".into()));
        assert_eq!(shorten_name("a\u{202e}b"), Err(NameError::Invalid));
    }

    #[test]
    fn dedupe() {
        assert_eq!(dedupe_name("Anna", &["anna", "Anna (2)"]), "Anna (3)");
        assert_eq!(dedupe_name("Bob", &["anna"]), "Bob");
        // still within the limit, so the name also works on the next visit
        let long = "x".repeat(20);
        assert_eq!(dedupe_name(&long, &[&long]), format!("{} (2)", "x".repeat(16)));
    }
}
