//! Languages the app offers, with the codes each service uses for them.

#[derive(Debug, PartialEq)]
pub struct Language {
    pub name: &'static str,
    /// ISO 639-1, used by the speech models and by this app.
    pub code: &'static str,
    /// Codes used by OpenSubtitles.
    pub subs: &'static [&'static str],
    /// Covered by Parakeet. The rest use Whisper.
    pub parakeet: bool,
}

const fn l(name: &'static str, code: &'static str, subs: &'static [&'static str], parakeet: bool) -> Language {
    Language {
        name,
        code,
        subs,
        parakeet,
    }
}

pub const LANGUAGES: &[Language] = &[
    l("English", "en", &["eng"], true),
    l("Arabic", "ar", &["ara"], false),
    l("Bengali", "bn", &["ben"], false),
    l("Bulgarian", "bg", &["bul"], true),
    l("Chinese", "zh", &["chi", "zho", "zht", "zhe"], false),
    l("Croatian", "hr", &["hrv"], true),
    l("Czech", "cs", &["cze", "ces"], true),
    l("Danish", "da", &["dan"], true),
    l("Dutch", "nl", &["dut", "nld"], true),
    l("Estonian", "et", &["est"], true),
    l("Finnish", "fi", &["fin"], true),
    l("French", "fr", &["fre", "fra"], true),
    l("German", "de", &["ger", "deu"], true),
    l("Greek", "el", &["ell", "gre"], true),
    l("Hebrew", "he", &["heb"], false),
    l("Hindi", "hi", &["hin"], false),
    l("Hungarian", "hu", &["hun"], true),
    l("Indonesian", "id", &["ind"], false),
    l("Italian", "it", &["ita"], true),
    l("Japanese", "ja", &["jpn"], false),
    l("Kannada", "kn", &["kan"], false),
    l("Korean", "ko", &["kor"], false),
    l("Latvian", "lv", &["lav"], true),
    l("Lithuanian", "lt", &["lit"], true),
    l("Malayalam", "ml", &["mal"], false),
    l("Marathi", "mr", &["mar"], false),
    l("Norwegian", "no", &["nor"], false),
    l("Persian", "fa", &["per", "fas"], false),
    l("Polish", "pl", &["pol"], true),
    l("Portuguese", "pt", &["por", "pob"], true),
    l("Romanian", "ro", &["rum", "ron"], true),
    l("Russian", "ru", &["rus"], true),
    l("Slovak", "sk", &["slo", "slk"], true),
    l("Slovenian", "sl", &["slv"], true),
    l("Spanish", "es", &["spa", "spl"], true),
    l("Swedish", "sv", &["swe"], true),
    l("Tamil", "ta", &["tam"], false),
    l("Telugu", "te", &["tel"], false),
    l("Thai", "th", &["tha"], false),
    l("Turkish", "tr", &["tur"], false),
    l("Ukrainian", "uk", &["ukr"], true),
    l("Urdu", "ur", &["urd"], false),
    l("Vietnamese", "vi", &["vie"], false),
];

pub fn find(code: &str) -> Option<&'static Language> {
    LANGUAGES
        .iter()
        .find(|l| l.code.eq_ignore_ascii_case(code) || l.name.eq_ignore_ascii_case(code))
}
