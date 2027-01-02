use super::*;

#[test]
fn case() {
    for name in ["BlogPostComment", "blogPostComment", "blog_post_comment", "blog-post comment", " Blog  post__comment "] {
        assert_eq!(name.snake(), "blog_post_comment", "{name}");
        assert_eq!(name.kebab(), "blog-post-comment", "{name}");
        assert_eq!(name.studly(), "BlogPostComment", "{name}");
        assert_eq!(name.camel(), "blogPostComment", "{name}");
        assert_eq!(name.headline(), "Blog Post Comment", "{name}");
    }
    assert_eq!("HTTPServer2Go".snake(), "http_server2_go");
    assert_eq!("HTTPServer".camel(), "httpServer");
    assert_eq!("a nice title, it's ANN'S".title(), "A Nice Title, It's Ann's");
    assert_eq!(("ann lee".upper_first(), "Ann".lower_first(), "élan".upper_first()), ("Ann lee".into(), "ann".into(), "Élan".into()));
    assert_eq!("cafe\u{301}s re\u{301}sume\u{301}".title(), "Cafe\u{301}s Re\u{301}sume\u{301}");
    assert_eq!(("IDs".snake(), "userIDsList".snake(), "APIKeys".kebab()), ("ids".into(), "user_ids_list".into(), "api-keys".into()));
    assert_eq!("blogPost".split_upper(), ["blog", "Post"]);
    assert_eq!("Post".split_upper(), ["Post"]);
    assert_eq!("Hello World!".slug(), "hello-world");
    assert_eq!("  Ann's / Café & Bar_2 ".slug(), "anns-café-bar-2");
    assert_eq!("नमस्ते दुनिया".slug(), "नमस्ते-दुनिया");
    assert_eq!("Hello World!".slug_with("_"), "hello_world");
    assert_eq!("Ünïcödé Straße".ascii(), "Unicode Strasse");
    for f in [Str::snake, Str::studly, Str::camel, Str::title, Str::headline, Str::upper_first, Str::slug, Str::plural, Str::singular] {
        assert_eq!(f(""), "");
    }
}

#[test]
fn plurals() {
    for (one, many) in [
        ("photo", "photos"),
        ("category", "categories"),
        ("child", "children"),
        ("BlogPost", "BlogPosts"),
        ("blog_post", "blog_posts"),
        ("SalesPerson", "SalesPeople"),
        ("person", "people"),
        ("day", "days"),
        ("box", "boxes"),
        ("branch", "branches"),
        ("address", "addresses"),
        ("status", "statuses"),
        ("bus", "buses"),
        ("house", "houses"),
        ("movie", "movies"),
        ("cache", "caches"),
        ("analysis", "analyses"),
        ("series", "series"),
        ("CHILD", "CHILDREN"),
        ("quiz", "quizzes"),
        ("response", "responses"),
        ("invoice", "invoices"),
        ("size", "sizes"),
        ("user", "users"),
        ("camera", "cameras"),
        ("database", "databases"),
        ("thesis", "theses"),
        ("process", "processes"),
        ("APIKey", "APIKeys"),
        ("HTTPUser", "HTTPUsers"),
        ("policeman", "policemen"),
        ("Saleswoman", "Saleswomen"),
        ("human", "humans"),
        ("specimen", "specimens"),
        ("grandchild", "grandchildren"),
        ("housewife", "housewives"),
        ("bookshelf", "bookshelves"),
        ("penknife", "penknives"),
        ("olive", "olives"),
        ("dormouse", "dormice"),
        ("bacterium", "bacteria"),
        ("axis", "axes"),
        ("bureau", "bureaus"),
        ("submenu", "submenus"),
        ("taxi", "taxis"),
        ("api", "apis"),
        ("stomach", "stomachs"),
        ("epoch", "epochs"),
        ("monarch", "monarchs"),
        ("church", "churches"),
        ("calorie", "calories"),
        ("selfie", "selfies"),
        ("brownie", "brownies"),
        ("necktie", "neckties"),
        ("city", "cities"),
        ("greenhouse", "greenhouses"),
        ("pause", "pauses"),
        ("abuse", "abuses"),
        ("refuse", "refuses"),
        ("recluse", "recluses"),
        ("virus", "viruses"),
        ("campus", "campuses"),
        ("mousse", "mousses"),
        ("class", "classes"),
        ("avalanche", "avalanches"),
        ("toothache", "toothaches"),
        ("coach", "coaches"),
        ("geocache", "geocaches"),
        ("synthesis", "syntheses"),
        ("prognosis", "prognoses"),
        ("nemesis", "nemeses"),
        ("rose", "roses"),
        ("base", "bases"),
        ("phase", "phases"),
        ("waltz", "waltzes"),
        ("fez", "fezzes"),
        ("iris", "irises"),
        ("metropolis", "metropolises"),
        ("canoe", "canoes"),
        ("shoe", "shoes"),
        ("id", "ids"),
        ("yes", "yeses"),
        ("chaos", "chaos"),
        ("sms", "sms"),
    ] {
        assert_eq!(one.plural(), many);
        assert_eq!(many.singular(), one);
        assert_eq!(many.plural(), many, "already plural");
        assert_eq!(one.singular(), one, "already singular");
    }
    assert_eq!(("IDs".singular(), "IDs".plural(), "APIs".singular()), ("ID".into(), "IDs".into(), "API".into()));
    assert_eq!(("volcanoes".singular(), "mosquitoes".singular()), ("volcano".into(), "mosquito".into()));
}

#[test]
fn parts() {
    let path = "app/Http/Kernel";
    assert_eq!((path.after("/"), path.after_last("/")), ("Http/Kernel", "Kernel"));
    assert_eq!((path.before("/"), path.before_last("/")), ("app", "app/Http"));
    for f in [Str::after, Str::after_last, Str::before, Str::before_last, Str::chop_start, Str::chop_end] {
        assert_eq!(f(path, "?"), path);
        assert_eq!(f(path, ""), path);
    }
    assert_eq!("[a] and [b]".between("[", "]"), "a] and [b");
    assert_eq!("[a] and [b]".between_first("[", "]"), "a");
    assert_eq!("https://a.test".chop_start("https://"), "a.test");
    assert_eq!("Photo.rs".chop_end(".rs"), "Photo");
    assert_eq!(("这是一段中文".take(2), "ab".take(9), "ab".take(0)), ("这是", "ab", ""));
}

#[test]
fn replacing() {
    assert_eq!(("this/string".start("/"), "/this/string".start("/")), ("/this/string".into(), "/this/string".into()));
    assert_eq!(("this".finish("/"), "this/".finish("/")), ("this/".into(), "this/".into()));
    assert_eq!("the fox the dog".replace_last("the", "a"), "the fox a dog");
    assert_eq!(("Hello World".replace_start("Hello", "Bye"), "Hello World".replace_start("World", "x")), ("Bye World".into(), "Hello World".into()));
    assert_eq!("Hello World".replace_end("World", "Ann"), "Hello Ann");
    assert_eq!("Tacos are great!".swap(&[("Tacos", "Burritos"), ("great", "fantastic")]), "Burritos are fantastic!");
    assert_eq!("a b".swap(&[("a", "b"), ("b", "a"), ("", "x")]), "b a");
}

#[test]
fn shortening() {
    let fox = "The quick brown fox";
    assert_eq!((fox.limit(9), fox.limit(10), fox.limit(19)), ("The quick...".into(), "The quick...".into(), fox.into()));
    assert_eq!(fox.limit_with(9, " →"), "The quick →");
    let text = "Perfectly balanced, as all things should be.";
    assert_eq!((text.words(3), text.words_with(3, " >>>")), ("Perfectly balanced, as...".into(), "Perfectly balanced, as >>>".into()));
    assert_eq!("two words ".words(2), "two words ");
    assert_eq!("This is my name".excerpt("my", 3).as_deref(), Some("...is my na..."));
    assert_eq!("This is my name".excerpt("NAME", 50).as_deref(), Some("This is my name"));
    assert_eq!("This is my name".excerpt("your", 3), None);
    assert_eq!(fox.word_wrap(10), "The quick\nbrown fox");
    assert_eq!("a verylongword b\nc".word_wrap(4), "a\nverylongword\nb\nc");
    assert_eq!("Hello   world".word_count(), 2);
}

#[test]
fn excerpt_finds_long_phrases_fast() {
    let started = std::time::Instant::now();
    let long = "नेपाली भाषा ".repeat(20_000);
    assert!(long.excerpt(&long, 1).is_some());
    assert_eq!("क".repeat(50_000).excerpt(&("क".repeat(16_000) + "ख"), 1), None);
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    assert_eq!("Die Straße ÉTÉ now".excerpt("été", 4).as_deref(), Some("...aße ÉTÉ now"));
    assert_eq!("İİİ Name".excerpt("name", 0).as_deref(), Some("...Name"));
    assert_eq!("abc".excerpt("", 1).as_deref(), Some("a..."));
}

#[test]
fn letters_with_marks_stay_whole() {
    assert_eq!(("किताब".take(1), "किताब".take(2), "👨‍👩‍👧 family".take(1)), ("कि", "किता", "👨‍👩‍👧"));
    assert_eq!(("नेपाली भाषा".limit(1), "किताब".mask('*', 1..)), ("ने...".into(), "कि**".into()));
    assert_eq!(("किताब".pad_end(5, '.'), "किताब".pad_start(5, '.')), ("किताब..".into(), "..किताब".into()));
    assert_eq!("मेरो किताब राम्रो".excerpt("किताब", 2).as_deref(), Some("...रो किताब रा..."));
}

#[test]
fn padding_masking_cleaning() {
    assert_eq!("42".pad_start(5, '0'), "00042");
    assert_eq!("James".pad_end(10, '-'), "James-----");
    assert_eq!("James".pad_both(10, '_'), "__James___");
    assert_eq!("James".pad_both(3, '_'), "James");
    assert_eq!("taylor@example.com".mask('*', 3..), "tay***************");
    assert_eq!("4242424242424242".mask('*', ..12), "************4242");
    assert_eq!("héllo".mask('*', 1..=2), "h**lo");
    assert_eq!("abc".mask('*', 9..), "abc");
    assert_eq!("  a    b\n c ".squish(), "a b c");
    assert_eq!("/docs//strings///methods aa".deduplicate('/'), "/docs/strings/methods aa");
    assert_eq!("(555) 123-4567".digits(), "5551234567");
}

#[test]
fn patterns() {
    for (text, pattern, fits) in [
        ("posts/1/edit", "posts/*", true),
        ("posts/1/edit", "*/edit", true),
        ("posts/1/edit", "posts/*/edit", true),
        ("posts", "posts/*", false),
        ("posts", "posts", true),
        ("posts", "Posts", false),
        ("", "*", true),
        ("aba", "ab*ba", false),
        ("a.b", "a?b", false),
        ("abcbc", "a*bc", true),
    ] {
        assert_eq!(text.resembles(pattern), fits, "{text} {pattern}");
    }
}

#[test]
fn random_and_ids() {
    let token = random(40);
    assert!(token.len() == 40 && token.chars().all(|c| c.is_ascii_alphanumeric()) && token != random(40));
    let p = password(3);
    assert!(p.len() == 3 && p.chars().any(char::is_alphabetic) && p.chars().any(char::is_numeric), "{p}");
    assert_eq!((password(0), password(2).len(), password(16).len()), (String::new(), 2, 16));
    assert_eq!((uuid().get_version_num(), uuid7().get_version_num()), (4, 7));
    let id = ulid();
    assert_eq!(id.to_string().len(), 26);
    assert_eq!(id.to_string().to_lowercase().parse::<Ulid>().unwrap(), id);
    assert_eq!(serde_json::from_value::<Ulid>(serde_json::to_value(id).unwrap()).unwrap(), id);
    for bad in ["", "81K7XRWX0E4CMFRGZ8F5T0XFJN", "01K7XRWX0E4CMFRGZ8F5T0XFJU", "é1K7XRWX0E4CMFRGZ8F5T0XFJ"] {
        assert!(bad.parse::<Ulid>().is_err(), "{bad}");
    }
}

#[tokio::test]
async fn ordered_ids_follow_the_clock() {
    crate::test_run::scope(async {
        crate::clock::freeze_time();
        let (id, uuid) = (ulid(), uuid7());
        crate::clock::travel(std::time::Duration::from_millis(1));
        assert!(ulid() > id && uuid7() > uuid);
    })
    .await;
}
