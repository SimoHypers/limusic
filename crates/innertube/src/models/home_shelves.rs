//! Which of home's known sections a shelf is, whatever language it came back in (#476).
//!
//! YouTube sends no id for a home shelf that survives a change of language: `shelfId` is a fresh
//! UUID on every response and the tracking params are the same for every shelf. Three are told
//! apart by where their "More" button goes. The rest only by title, so this holds YouTube's own
//! wording for each in every language the app sends as `hl` (`CATALOGS` in native/src/i18n.rs),
//! captured from live signed-in feeds on 2026-10-15 and again on 2026-12-07 (Arabic on 2026-12-22).
//!
//! That second capture was forced by a rename: YouTube reworded "Quick picks" to a localized
//! "Song mixes" everywhere, and only English and German were known here, so every other language
//! lost the kind and with it the shelf's place in a customised home (#941). A title missing here
//! costs that shelf its kind, its slot in Edit home and its rank. The rank is what makes it look
//! gone, since an unranked shelf sorts to the bottom of the feed. When YouTube rewords one, add the
//! new wording next to the old rather than replacing it.
//!
//! Not by layout: "Song mixes" (Quick picks) and "Covers and remixes" are the same 4-row list with
//! the same "Play all" button in every language, so only the title tells them apart.

/// Kinds named by their "More" button's `browseId`, the same in every language.
const BY_MORE: &[(&str, &str)] = &[
    ("FEmusic_library_landing", "from_library"),
    ("FEmusic_new_releases_albums", "new_releases"),
    ("FEmusic_mixed_for_you", "mixed_for_you"),
];

/// Kinds named by title, every language in one list. Each title was paired with its kind by the
/// cards it shared with the English shelf, or by its "More" target; pt-BR's first titles came from
/// shelves a Portuguese UI had shown, by meaning. A language missing from a kind is one whose feed
/// did not carry that shelf on the day of the capture. Compared through
/// [`normalise`], so case and spacing never matter.
const BY_TITLE: &[(&str, &[&str])] = &[
    (
        "listen_again",
        &[
            "Listen again",              // en
            "الاستماع مجددًا",             // ar
            "Слушайте отново",           // bg
            "Poslechnout znovu",         // cs
            "Noch mal anhören",          // de
            "Vuelve a escucharlo",       // es
            "Uuesti kuulamiseks",        // et
            "Réécouter",                 // fr
            "Érdemes újra meghallgatni", // hu
            "Dengarkan lagi",            // id
            "Ascolta di nuovo",          // it
            "もう一度聴く",              // ja
            "다시 듣기",                 // ko
            "Posłuchaj jeszcze raz",     // pl
            "Ouvir de novo",             // pt-BR
            "Ouvir novamente",           // pt-PT
            "Ascultă din nou",           // ro
            "Послушать ещё раз",         // ru
            "Dëgjo sërish",              // sq
            "மீண்டும் கேளுங்கள்",             // ta
            "ฟังอีกครั้ง",                   // th
            "Yeniden dinleyin",          // tr
            "Послухати ще раз",          // uk
            "Nghe lại",                  // vi
            "再听一遍",                  // zh-Hans
            "再聽一次",                  // zh-Hant
        ],
    ),
    (
        // A "STATION" shelf of song cards, new by 2026-11-15.
        "listen_together",
        &[
            "Listen together",   // en
            "لنستمع معًا",        // ar
            "Gemeinsam anhören", // de
        ],
    ),
    (
        "quick_picks",
        &[
            "Quick picks",               // en
            "Song mixes",                // en, renamed by 2026-11-15
            "ميكسات الأغاني",             // ar
            "Миксове по песни",          // bg
            "Mixy skladeb",              // cs
            "Schnellauswahl",            // de
            "Song-Mixe",                 // de, renamed by 2026-11-15
            "Selecciones rápidas",       // es
            "Mixes de canciones",        // es
            "Loo miksid",                // et
            "Sélection rapide",          // fr
            "Mix de titres",             // fr
            "Egyvelegek",                // hu
            "Pilihan cepat",             // id
            "Mix lagu",                  // id
            "Scelte rapide",             // it
            "Mix brani",                 // it
            "おすすめ",                  // ja
            "曲のミックス",              // ja
            "빠른 선곡",                 // ko
            "노래 믹스",                 // ko
            "ഗാന മിക്സുകൾ",                 // ml
            "Szybki wybór",              // pl
            "Składanki na bazie utworu", // pl
            "Escolha a dedo",            // pt-BR
            "Mixes de músicas",          // pt-BR, pt-PT
            "Escolhas rápidas",          // pt-PT
            "Selecții rapide",           // ro
            "Mixaje de melodii",         // ro
            "Рекомендуем",               // ru
            "Миксы из треков",           // ru
            "Përzierjet e këngëve",      // sq
            "விரைவுத் தேர்வுகள்",           // ta
            "பாடல் மிக்ஸ்கள்",                // ta
            "มิกซ์เพลง",                   // th
            "Hızlı seçimler",            // tr
            "Şarkı mix'leri",            // tr
            "Швидкий вибір",             // uk
            "Мікси з пісень",            // uk
            "Chọn nhanh đài phát",       // vi
            "Tuyển tập bài hát",         // vi
            "猜你喜欢",                  // zh-Hans
            "歌曲合辑",                  // zh-Hans
            "歌曲快選",                  // zh-Hant
            "歌曲合輯",                  // zh-Hant
        ],
    ),
    (
        "from_library",
        &[
            "From your library",         // en
            "От библиотеката ви",        // bg
            "Aus deiner Mediathek",      // de
            "De tu biblioteca",          // es
            "Teie kogust",               // et
            "De votre bibliothèque",     // fr
            "A könyvtárból",             // hu
            "Dari koleksi Anda",         // id
            "Dalla tua raccolta",        // it
            "ライブラリから",            // ja
            "내 보관함에 있는 음악",     // ko
            "Z Twojej biblioteki",       // pl
            "Da sua biblioteca",         // pt-BR
            "Din biblioteca ta",         // ro
            "Из вашей библиотеки",       // ru
            "உங்கள் லைப்ரரியிலிருந்து",      // ta
            "จากคลังของคุณ",               // th
            "Kitaplığınızdan",           // tr
            "З вашої бібліотеки",        // uk
            "Dựa trên thư viện của bạn", // vi
            "来自你的媒体库",            // zh-Hans
            "你的媒體庫",                // zh-Hant
        ],
    ),
    (
        "community",
        &[
            "From the community",             // en
            "من إنشاء أفراد المنتدى",         // ar
            "От общността",                   // bg
            "Od komunity",                    // cs
            "Aus der Community",              // de
            "De la comunidad",                // es
            "De la communauté",               // fr
            "A közösségtől",                  // hu
            "Dari komunitas",                 // id
            "Dalla community",                // it
            "コミュニティから",               // ja
            "커뮤니티 제공",                  // ko
            "Od społeczności",                // pl
            "Da comunidade",                  // pt-BR
            "De la comunitate",               // ro
            "Плейлисты других пользователей", // ru
            "Nga komuniteti",                 // sq
            "பிறர் உருவாக்கியவை",                // ta
            "จากชุมชน",                        // th
            "Topluluktan",                    // tr
            "Від спільноти",                  // uk
            "Danh sách phát mọi người tạo",   // vi
            "来自社区",                       // zh-Hans
            "社群播放清單",                   // zh-Hant
        ],
    ),
    (
        "forgotten",
        &[
            "Forgotten favorites",                             // en
            "محتوى مفضّل لم تستمع إليه مؤخرًا",                  // ar
            "Любими за преоткриване",                          // bg
            "Dříve oblíbené",                                  // cs
            "Vergessene Favoriten",                            // de
            "Favoritos olvidados",                             // es
            "Unustatud lemmikud",                              // et
            "Favoris à redécouvrir",                           // fr
            "Régebben hallgatott kedvencek",                   // hu
            "Favorit yang terlupakan",                         // id
            "Preferiti che non ascolti da un po'",             // it
            "最近聞いていないお気に入り",                      // ja
            "잊고 있던 좋은 음악",                             // ko
            "Ulubione utwory z przeszłości",                   // pl
            "Favoritos antigos",                               // pt-BR
            "Favoritos esquecidos",                            // pt-PT
            "Preferințe uitate",                               // ro
            "Вы давно не слушали",                             // ru
            "Të preferuarat e harruara",                       // sq
            "நீண்டநாள் கேட்காத, பிடித்தமான பாடல்கள்",                     // ta
            "รายการโปรดที่ถูกลืม",                                 // th
            "Unutulan favoriler",                              // tr
            "Забуте вибране",                                  // uk
            "Những bản nhạc yêu thích dần trôi vào quên lãng", // vi
            "老歌重温",                                        // zh-Hans
            "重溫舊愛",                                        // zh-Hant
        ],
    ),
    (
        "fresh_finds",
        &[
            "Fresh finds, old favorites",                        // en
            "Neue Empfehlungen, alte Favoriten",                 // de
            "Nuevos descubrimientos y los favoritos de siempre", // es
            "Nouveautés et classiques",                          // fr
            "Temuan baru, favorit lama",                         // id
            "Nuove scoperte, vecchi successi",                   // it
            "新しい曲や過去のお気に入り",                        // ja
            "새로 발견한 곡과 기존 인기곡",                      // ko
            "Nowości i ulubione stare przeboje",                 // pl
            "Novidades e clássicos",                             // pt-BR
            "Descoperiri noi, preferate vechi",                  // ro
            "Новинки и любимые треки",                           // ru
            "புதிதாகக் கண்டறிந்தவையும் விருப்பமான பழையவையும்",           // ta
            "Yeni keşifler ve eski favoriler",                   // tr
            "Нові й старі улюблені пісні",                       // uk
            "Nhạc mới và những ca khúc cũ bạn thích",            // vi
            "新鲜好歌，挚爱经典",                                // zh-Hans
            "新歌舊愛，一次滿足",                                // zh-Hant
        ],
    ),
    (
        "albums_for_you",
        &[
            "Albums for you",               // en
            "Álbumes para ti",              // es
            "Albumok neked",                // hu
            "Album untuk kamu",             // id
            "맞춤 추천 앨범",               // ko
            "Albumy dla Ciebie",            // pl
            "Albume pentru tine",           // ro
            "Альбомы для вас",              // ru
            "Albume për ty",                // sq
            "உங்களுக்கான ஆல்பங்கள்",              // ta
            "Sizin için önerilen albümler", // tr
            "Альбоми для вас",              // uk
            "Đĩa nhạc cho bạn",             // vi
            "專屬推薦專輯",                 // zh-Hant
        ],
    ),
    (
        "trending",
        &[
            "Trending songs for you",          // en
            "أغانٍ رائجة مقترَحة لك",            // ar
            "Brani di tendenza per te",        // it
            "Músicas em alta para você",       // pt-BR
            "Melodii în tendințe pentru tine", // ro
            "Трендовые треки для вас",         // ru
            "Këngët në tendencë për ty",       // sq
        ],
    ),
    (
        "featured_playlists",
        &[
            "Featured playlists for you",                // en
            "Listas de reproducción destacadas para ti", // es
            "Esiletoodud esitusloendid teie jaoks",      // et
            "Playlists sélectionnées pour vous",         // fr
            "나를 위한 추천 재생목록",                   // ko
            "Playlists em destaque para você",           // pt-BR
            "Playlists em destaque para si",             // pt-PT
            "你的精選播放清單",                          // zh-Hant
        ],
    ),
    (
        "new_releases",
        &[
            "New releases",                      // en
            "إصدارات جديدة",                     // ar
            "Нова музика",                       // bg
            "Novinky",                           // cs
            "Neuerscheinungen",                  // de
            "Últimos lanzamientos",              // es
            "Uued",                              // et
            "Nouveautés",                        // fr
            "Újdonságok",                        // hu
            "Rilis baru",                        // id
            "Nuove uscite",                      // it
            "新作",                              // ja
            "최신 음악",                         // ko
            "Nowości",                           // pl
            "Lançamentos",                       // pt-BR
            "Novos lançamentos",                 // pt-PT
            "Lansări noi",                       // ro
            "Новые релизы",                      // ru
            "Publikime të reja",                 // sq
            "புதிய வெளியீடுகள்",                   // ta
            "มาใหม่",                             // th
            "Yeni çıkanlar",                     // tr
            "Новинки",                           // uk
            "Đĩa nhạc và đĩa đơn mới phát hành", // vi
            "新曲上线",                          // zh-Hans
            "最新發行",                          // zh-Hant
        ],
    ),
    (
        "mixed_for_you",
        &[
            "Mixed for you",                    // en
            "أغانٍ تناسب ذوقك",                  // ar
            "Миксове за вас",                   // bg
            "Mixy pro vás",                     // cs
            "Empfohlene Mixe",                  // de
            "Mixes personalizados",             // es
            "Teile miksitud",                   // et
            "Mixés pour vous",                  // fr
            "Egyveleg neked",                   // hu
            "Kompilasi untuk Anda",             // id
            "Mixtape per te",                   // it
            "おすすめのミックス",               // ja
            "맞춤 믹스",                        // ko
            "Składanki dla Ciebie",             // pl
            "Mixtapes criadas para você",       // pt-BR
            "Seleções de mixes personalizadas", // pt-PT
            "Mixate pentru tine",               // ro
            "Миксы для вас",                    // ru
            "Të përziera për ty",               // sq
            "உங்களுக்கான இசைக் கலவைகள்",             // ta
            "มิกซ์สำหรับคุณ",                       // th
            "Sizin için derlenenler",           // tr
            "Мікси для вас",                    // uk
            "Tuyển tập nhạc cho bạn",           // vi
            "个性化合辑",                       // zh-Hans
            "為你推薦的合輯",                   // zh-Hant
        ],
    ),
    (
        "daily_discover",
        &[
            "Your daily discover",          // en
            "اقتراحات يومية",               // ar
            "Ежедневните ви открития",      // bg
            "Vaše denní objevování",        // cs
            "Deine Empfehlungen des Tages", // de
            "Tu descubrimiento diario",     // es
            "Teile täna avastamiseks",      // et
            "Votre découverte du jour",     // fr
            "Napi felfedezések",            // hu
            "Rekomendasi harian Anda",      // id
            "La tua scoperta quotidiana",   // it
            "毎日のおすすめ",               // ja
            "오늘의 발견",                  // ko
            "Nowości na dziś",              // pl
            "Suas descobertas diárias",     // pt-BR
            "A sua descoberta diária",      // pt-PT
            "Descoperirea ta zilnică",      // ro
            "Находки дня",                  // ru
            "Zbulimi yt i përditshëm",      // sq
            "தினசரிப் பரிந்துரைகள்",           // ta
            "แทร็กใหม่ประจำวัน",               // th
            "Günlük keşif",                 // tr
            "Щоденні рекомендації",         // uk
            "Nhạc mới mỗi ngày",            // vi
            "每日发现",                     // zh-Hans
            "每日探索",                     // zh-Hant
        ],
    ),
    (
        "music_videos",
        &[
            "Music videos for you",          // en
            "Музикални видеоклипове за вас", // bg
            "Hudební videa pro vás",         // cs
            "Musikvideos für dich",          // de
            "Clips musicaux pour vous",      // fr
            "Video musicali per te",         // it
            "おすすめのミュージック ビデオ", // ja
            "맞춤 추천 뮤직비디오",          // ko
            "നിങ്ങൾക്കുള്ള സംഗീത വീഡിയോകൾ",      // ml
            "Teledyski dla Ciebie",          // pl
            "Vídeos de música recomendados", // pt-BR
            "Музичні відео для вас",         // uk
            "为你推荐的音乐视频",            // zh-Hans
        ],
    ),
];

/// `name` as the static name of one of these kinds, when it is one: a cached feed read back.
pub(super) fn known(name: &str) -> Option<&'static str> {
    BY_MORE.iter().map(|&(_, k)| k).chain(BY_TITLE.iter().map(|&(k, _)| k)).find(|k| *k == name)
}

/// A title as it gets compared: lowercased, and every run of whitespace collapsed to one space.
/// YouTube's localized titles carry non-breaking spaces ("Od\u{a0}komunity"), which are a different
/// byte but the same word.
fn normalise(title: &str) -> String {
    title.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join(" ")
}

pub(super) fn kind(title: &str, more_browse_id: Option<&str>) -> Option<&'static str> {
    if let Some(&(_, k)) = BY_MORE.iter().find(|(id, _)| Some(*id) == more_browse_id) {
        return Some(k);
    }
    let title = normalise(title);
    BY_TITLE.iter().find(|(_, ts)| ts.iter().any(|t| normalise(t) == title)).map(|&(k, _)| k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_kind_in_every_language() {
        assert_eq!(kind("Quick picks", None), Some("quick_picks"));
        assert_eq!(kind("Schnellauswahl", None), Some("quick_picks"));
        assert_eq!(kind("  quick PICKS ", None), Some("quick_picks"));
        assert_eq!(kind("Song mixes", None), Some("quick_picks"));
        assert_eq!(kind("Escolhas rápidas", None), Some("quick_picks"));
        assert_eq!(kind("Gemeinsam anhören", None), Some("listen_together"));
        assert_eq!(kind("Indila", None), None);
    }

    /// The rename to "Song mixes" landed localized in every locale, and a language left out here
    /// loses the shelf's rank: it sorts to the bottom of a home the user arranged (#941).
    #[test]
    fn the_song_mixes_rename_is_known_in_every_locale() {
        for title in [
            "Song mixes",                // en
            "ميكسات الأغاني",             // ar
            "Миксове по песни",          // bg
            "Mixy skladeb",              // cs
            "Song-Mixe",                 // de
            "Mixes de canciones",        // es
            "Loo miksid",                // et
            "Mix de titres",             // fr
            "Egyvelegek",                // hu
            "Mix lagu",                  // id
            "Mix brani",                 // it
            "曲のミックス",              // ja
            "노래 믹스",                 // ko
            "ഗാന മിക്സുകൾ",                 // ml
            "Składanki na bazie utworu", // pl
            "Mixes de músicas",          // pt-BR, pt-PT
            "Mixaje de melodii",         // ro
            "Миксы из треков",           // ru
            "Përzierjet e këngëve",      // sq
            "பாடல் மிக்ஸ்கள்",                // ta
            "มิกซ์เพลง",                   // th
            "Şarkı mix'leri",            // tr
            "Мікси з пісень",            // uk
            "Tuyển tập bài hát",         // vi
            "歌曲合辑",                  // zh-Hans
            "歌曲合輯",                  // zh-Hant
        ] {
            assert_eq!(kind(title, None), Some("quick_picks"), "{title}");
        }
    }

    /// A localized title can carry a non-breaking space, which is a different byte but the same
    /// word: Czech's community shelf would otherwise never match.
    #[test]
    fn a_non_breaking_space_still_matches() {
        assert_eq!(kind("Od\u{a0}komunity", None), Some("community"));
    }

    #[test]
    fn more_button_beats_title() {
        assert_eq!(
            kind("Whatever YouTube calls it", Some("FEmusic_mixed_for_you")),
            Some("mixed_for_you")
        );
        assert_eq!(kind("Recaps", Some("UCSHA8mp4xBmODSJc4nKiaug")), None);
    }

    /// Edited by hand, so guard the one mistake that would go unnoticed: a title under two kinds
    /// (the first one listed would silently win).
    #[test]
    fn no_title_names_two_kinds() {
        let mut seen = std::collections::HashMap::new();
        for (k, ts) in BY_TITLE {
            for t in *ts {
                if let Some(other) = seen.insert(normalise(t), *k) {
                    assert_eq!(other, *k, "{t:?} is listed under {other} and {k}");
                }
            }
        }
    }
}
