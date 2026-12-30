use proc_macro2::TokenStream;
use quote::quote;
use syn::meta::ParseNestedMeta;
use syn::parse::ParseStream;
use syn::{Data, DeriveInput, Expr, Fields, Lit, LitInt, LitStr};

#[derive(Default)]
struct Rules {
    required: bool,
    email: bool,
    url: bool,
    nested: bool,
    min: Option<(TokenStream, String)>,
    max: Option<(TokenStream, String)>,
    regex: Option<LitStr>,
    custom: Vec<syn::Path>,
    image: bool,
    extensions: Option<LitStr>,
    min_kilobytes: Option<LitInt>,
    max_kilobytes: Option<LitInt>,
    message: Option<LitStr>,
    label: Option<LitStr>,
    date: bool,
    datetime: bool,
    date_format: Option<LitStr>,
    timezone: bool,
    /// `after(starts_on)`: the rule and the other field.
    against: Vec<(&'static DateRule, syn::Ident)>,
    /// `today_or_after` and the like.
    today: Vec<&'static DateRule>,
    confirmed: Option<proc_macro2::Span>,
    one_of: Vec<Lit>,
    /// `required_if(payment, "card")`: the other field and its values.
    required_if: Vec<(syn::Ident, Vec<Lit>)>,
    /// `unique(...)` and `exists(...)`: table, column and what is asked.
    database: Vec<(LitStr, LitStr, TokenStream)>,
    /// `password(min = 10, numbers)`: the length and which characters it needs,
    /// in the order of `PASSWORD`.
    password: Option<(usize, [bool; 4])>,
    /// The rules in `each(...)`.
    each: Option<Box<Rules>>,
    /// The rules that are one test.
    checks: Vec<Check>,
    /// Statements adding these rules to the schema `s`.
    schema: Vec<TokenStream>,
}

/// A rule that is one test.
struct Check {
    /// The key of its message.
    message: TokenStream,
    /// What the message names besides the field: `("max", "5")`.
    values: TokenStream,
    /// Other fields it reads, and how the message names them.
    others: (&'static str, Vec<syn::Ident>),
    /// Whether `value`, a reference to the field, passes.
    passes: TokenStream,
}

impl Check {
    fn new(message: &str, passes: TokenStream) -> Self {
        Self { message: quote!(#message), values: quote!(), others: ("other", Vec::new()), passes }
    }
    fn values(mut self, values: TokenStream) -> Self {
        self.values = values;
        self
    }
    fn other(mut self, field: &syn::Ident) -> Self {
        self.others.1.push(field.clone());
        self
    }
}

const PASSWORD: [&str; 4] = ["letters", "mixed_case", "numbers", "symbols"];

/// Rules on text without a setting; each is a function in `validation::rules`.
const TEXT: &[&str] = &[
    "alpha",
    "alpha_num",
    "alpha_dash",
    "ascii",
    "lowercase",
    "uppercase",
    "ip",
    "ipv4",
    "ipv6",
    "mac_address",
    "hex_color",
    "uuid",
    "ulid",
    "json",
];

const NAMES: &str = "required, required_if, required_unless, required_with, required_with_all, required_without, required_without_all, prohibited, prohibited_if, accepted, accepted_if, declined, confirmed, same, different, one_of, not_one_of, distinct, each, nested, unique, exists, password, current_password, email, url, regex, not_regex, alpha, alpha_num, alpha_dash, ascii, lowercase, uppercase, starts_with, ends_with, doesnt_start_with, doesnt_end_with, digits, uuid, ulid, json, ip, ipv4, ipv6, mac_address, hex_color, timezone, min, max, length, size, gt, gte, lt, lte, multiple_of, max_decimals, image, extensions, min_kilobytes, max_kilobytes, dimensions, date, datetime, date_format, after, after_or_equal, before, before_or_equal, date_equals, after_today, today_or_after, before_today, today_or_before, custom, label, message";

/// A rule comparing two dates: its name and how they compare.
struct DateRule(&'static str, fn() -> TokenStream);

const AGAINST: &[DateRule] = &[
    DateRule("after", || quote!(a > b)),
    DateRule("after_or_equal", || quote!(a >= b)),
    DateRule("before", || quote!(a < b)),
    DateRule("before_or_equal", || quote!(a <= b)),
    DateRule("date_equals", || quote!(a == b)),
];
const TODAY: &[DateRule] = &[
    DateRule("after_today", || quote!(a > b)),
    DateRule("today_or_after", || quote!(a >= b)),
    DateRule("before_today", || quote!(a < b)),
    DateRule("today_or_before", || quote!(a <= b)),
];

/// The values in `one_of("draft", "published")`.
fn literals(input: ParseStream) -> syn::Result<Vec<Lit>> {
    let list = input.parse_terminated(<Lit as syn::parse::Parse>::parse, syn::Token![,])?;
    if list.is_empty() {
        return Err(input.error("list the values, like `\"draft\", \"published\"`"));
    }
    for value in &list {
        literal_text(value)?;
    }
    Ok(list.into_iter().collect())
}

fn literal_text(value: &Lit) -> syn::Result<String> {
    match value {
        Lit::Str(s) => Ok(s.value()),
        Lit::Int(i) => Ok(i.base10_digits().to_string()),
        Lit::Bool(b) => Ok(b.value.to_string()),
        _ => Err(syn::Error::new_spanned(value, "expected a text, a whole number, `true` or `false`")),
    }
}

/// `("users", "email", ignore(route), ignore_case)` of `unique` and `exists`.
fn database_rule(input: ParseStream, unique: bool) -> syn::Result<(LitStr, LitStr, TokenStream)> {
    let v = quote!(::chyabrung::validation);
    let none = quote!(::core::option::Option::None);
    let table: LitStr = input.parse()?;
    if input.is_empty() {
        return Err(syn::Error::new_spanned(&table, "name the table and the column: `(\"users\", \"email\")`"));
    }
    input.parse::<syn::Token![,]>()?;
    let column: LitStr = input.parse()?;
    for name in [&table, &column] {
        if name.value().is_empty() || !name.value().chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.')) {
            return Err(syn::Error::new_spanned(name, "expected a name with letters, digits and _"));
        }
    }
    let (mut ignore, mut ignore_case) = (none.clone(), false);
    while !input.is_empty() {
        input.parse::<syn::Token![,]>()?;
        if input.is_empty() {
            break;
        }
        let word: syn::Ident = input.parse()?;
        if unique && word == "ignore_case" {
            ignore_case = true;
        } else if unique && word == "ignore" {
            let what;
            syn::parenthesized!(what in input);
            let who: syn::Ident = what.parse()?;
            let row = if who == "auth" {
                quote!(#v::Ignore::Auth)
            } else if who == "route" && what.peek(syn::token::Paren) {
                let name;
                syn::parenthesized!(name in what);
                let name: LitStr = name.parse()?;
                quote!(#v::Ignore::Route(::core::option::Option::Some(#name)))
            } else if who == "route" {
                quote!(#v::Ignore::Route(#none))
            } else {
                return Err(syn::Error::new(who.span(), "expected `ignore(route)`, `ignore(route(\"user\"))` or `ignore(auth)`"));
            };
            ignore = quote!(::core::option::Option::Some(#row));
        } else {
            let hint = if unique { "expected `ignore(route)`, `ignore(auth)` or `ignore_case`" } else { "`exists` takes only a table and a column" };
            return Err(syn::Error::new(word.span(), hint));
        }
    }
    let kind = if unique {
        quote!(#v::DatabaseRuleKind::Unique { ignore: #ignore, ignore_case: #ignore_case })
    } else {
        quote!(#v::DatabaseRuleKind::Exists)
    };
    Ok((table, column, kind))
}

/// Parse what a rule has in brackets.
fn inside<T>(meta: &ParseNestedMeta, example: &str, parse: impl FnOnce(ParseStream) -> syn::Result<T>) -> syn::Result<T> {
    if !meta.input.peek(syn::token::Paren) {
        return Err(meta.error(format!("write it like `{example}`")));
    }
    let content;
    syn::parenthesized!(content in meta.input);
    parse(&content)
}

/// `(plan, "pro", "team")`: another field and its values.
fn field_and_values(input: ParseStream) -> syn::Result<(syn::Ident, Vec<String>)> {
    let other = input.parse()?;
    input.parse::<syn::Token![,]>()?;
    Ok((other, texts(input)?))
}

fn texts(input: ParseStream) -> syn::Result<Vec<String>> {
    literals(input)?.iter().map(literal_text).collect()
}

fn whole(meta: &ParseNestedMeta) -> syn::Result<usize> {
    meta.value()?.parse::<LitInt>()?.base10_parse()
}

/// The rules that are one test. `None`: not one of them.
fn parse_check(name: &str, meta: &ParseNestedMeta, schema: &mut Vec<TokenStream>) -> syn::Result<Option<Check>> {
    let v = quote!(::chyabrung::validation::rules);
    let oa = quote!(::chyabrung::openapi);
    let mut annotate = |key: &str, value: TokenStream| schema.push(quote!(let s = #oa::annotate(s, #key, ::chyabrung::serde_json::json!(#value));));
    let check = match name {
        _ if TEXT.contains(&name) => {
            if matches!(name, "ipv4" | "ipv6" | "uuid") {
                annotate("format", quote!(#name));
            }
            let test = quote::format_ident!("{name}");
            Check::new(name, quote!(#v::every(value, #v::#test)))
        }
        "accepted" => Check::new(name, quote!(#v::has_value(value, #v::YES))),
        "declined" => Check::new(name, quote!(#v::has_value(value, #v::NO))),
        "accepted_if" | "required_unless" | "prohibited_if" => {
            let (other, values) = inside(meta, &format!("{name}(plan, \"pro\")"), field_and_values)?;
            let list = values.join(", ");
            let has = quote!(#v::has_value(&self.#other, &[#(#values),*]));
            let passes = match name {
                "accepted_if" => quote!(!#has || #v::has_value(value, #v::YES)),
                "required_unless" => quote!(#has || value.is_present()),
                _ => quote!(!#has || !value.is_present()),
            };
            Check::new(name, passes).values(quote!(("value", #list))).other(&other)
        }
        "required_with" | "required_with_all" | "required_without" | "required_without_all" => {
            let others = inside(meta, &format!("{name}(phone)"), |input| {
                let list = input.parse_terminated(<syn::Ident as syn::parse::Parse>::parse, syn::Token![,])?;
                if list.is_empty() {
                    return Err(input.error("name the other fields"));
                }
                Ok(list.into_iter().collect::<Vec<_>>())
            })?;
            let list = quote!(&[#(&self.#others),*]);
            let free = match name {
                "required_with" => quote!(!#v::any_present(#list)),
                "required_with_all" => quote!(!#v::all_present(#list)),
                "required_without" => quote!(#v::all_present(#list)),
                _ => quote!(#v::any_present(#list)),
            };
            let mut check = Check::new(name, quote!(value.is_present() || #free));
            check.others = ("others", others);
            check
        }
        "prohibited" => Check::new(name, quote!(!value.is_present())),
        "same" | "different" => {
            let other: syn::Ident = inside(meta, &format!("{name}(email)"), |input| input.parse())?;
            let test = quote::format_ident!("{name}");
            Check::new(name, quote!(#v::#test(value, &self.#other))).other(&other)
        }
        "not_one_of" => {
            let values = inside(meta, "not_one_of(\"admin\", \"root\")", texts)?;
            Check::new(name, quote!(#v::every(value, |s| ![#(#values),*].contains(&s))))
        }
        "distinct" => {
            annotate("uniqueItems", quote!(true));
            Check::new(name, quote!(#v::distinct(value)))
        }
        "starts_with" | "ends_with" | "doesnt_start_with" | "doesnt_end_with" => {
            let values = inside(meta, &format!("{name}(\"a\", \"b\")"), texts)?;
            let list = values.join(", ");
            let test = if name.contains("start") { quote!(starts_with) } else { quote!(ends_with) };
            let not = name.starts_with("doesnt").then(|| quote!(!));
            Check::new(name, quote!(#v::every(value, |s| #not [#(#values),*].iter().any(|part| s.#test(*part))))).values(quote!(("values", #list)))
        }
        "not_regex" => {
            let pattern: LitStr = meta.value()?.parse()?;
            Check::new(
                "regex",
                quote!({
                    static RE: ::std::sync::OnceLock<::std::option::Option<#v::RegexType>> = ::std::sync::OnceLock::new();
                    #v::every(value, |s| #v::regex_avoided(&RE, #pattern, s))
                }),
            )
        }
        "digits" => {
            let (mut min, mut max) = (1, usize::MAX);
            if meta.input.peek(syn::token::Paren) {
                let mut set = [false; 2];
                meta.parse_nested_meta(|inner| {
                    if inner.path.is_ident("min") {
                        (min, set[0]) = (whole(&inner)?, true);
                    } else if inner.path.is_ident("max") {
                        (max, set[1]) = (whole(&inner)?, true);
                    } else {
                        return Err(inner.error("expected `min` or `max`"));
                    }
                    Ok(())
                })?;
                if set != [true; 2] || min > max {
                    return Err(meta.error("write it like `digits = 6` or `digits(min = 4, max = 6)`"));
                }
            } else {
                min = whole(meta)?;
                max = min;
            }
            let (low, high) = (min.to_string(), max.to_string());
            let (name, pattern) =
                if min == max { ("digits", format!("^[0-9]{{{min}}}$")) } else { ("digits_between", format!("^[0-9]{{{min},{max}}}$")) };
            annotate("pattern", quote!(#pattern));
            Check::new(name, quote!(#v::every(value, |s| #v::digits(s, #min, #max)))).values(quote!(("digits", #low), ("min", #low), ("max", #high)))
        }
        "size" => {
            let (n, text) = number(&meta.value()?.parse()?)?;
            schema.push(quote!(let s = #oa::constrain(s, ::core::option::Option::Some(#n), ::core::option::Option::Some(#n));));
            let mut check = Check::new(name, quote!(value.measure().map_or(true, |n| n == #n))).values(quote!(("size", #text)));
            check.message = quote!(&::std::format!("size.{}", value.unit()));
            check
        }
        "gt" | "gte" | "lt" | "lte" => {
            let test = match name {
                "gt" => quote!(a > b),
                "gte" => quote!(a >= b),
                "lt" => quote!(a < b),
                _ => quote!(a <= b),
            };
            inside(meta, &format!("{name}(price)` or `{name}(0)"), |input| {
                if input.peek(syn::Ident) {
                    let other: syn::Ident = input.parse()?;
                    return Ok(Check::new(name, quote!(#v::compare_numbers(value, &self.#other, |a, b| #test))).other(&other));
                }
                let (n, text) = number(&input.parse()?)?;
                Ok(Check::new(name, quote!(#v::compare_numbers(value, &#n, |a, b| #test))).values(quote!(("other", #text))))
            })?
        }
        "multiple_of" => {
            let step: Expr = meta.value()?.parse()?;
            let (n, text) = number(&step)?;
            if text.parse::<f64>().map_or(true, |n| n <= 0.0) {
                return Err(syn::Error::new_spanned(step, "expected a number above 0"));
            }
            annotate("multipleOf", quote!(#step));
            Check::new(name, quote!(#v::multiple_of(value, #n))).values(quote!(("step", #text)))
        }
        "max_decimals" => {
            let max = whole(meta)?;
            let text = max.to_string();
            Check::new(name, quote!(#v::max_decimals(value, #max))).values(quote!(("max", #text)))
        }
        "dimensions" => {
            let mut limits = Vec::new();
            if !meta.input.peek(syn::token::Paren) {
                return Err(meta.error("write it like `dimensions(min_width = 200, ratio = \"16/9\")`"));
            }
            meta.parse_nested_meta(|inner| {
                let Some(key) = inner.path.get_ident().cloned() else { return Err(inner.error("expected a name like `min_width`")) };
                if key == "ratio" {
                    let ratio: LitStr = inner.value()?.parse()?;
                    let text = ratio.value();
                    let sides = text.split_once('/').and_then(|(w, h)| Some((w.trim().parse::<usize>().ok()?, h.trim().parse::<usize>().ok()?)));
                    let Some((w, h)) = sides.filter(|(w, h)| *w > 0 && *h > 0) else {
                        return Err(syn::Error::new_spanned(ratio, "expected width/height, like `\"16/9\"`"));
                    };
                    limits.push(quote!(ratio: ::core::option::Option::Some((#w, #h))));
                } else if ["width", "height", "min_width", "min_height", "max_width", "max_height"].iter().any(|k| key == k) {
                    let pixels = whole(&inner)?;
                    limits.push(quote!(#key: ::core::option::Option::Some(#pixels)));
                } else {
                    return Err(inner.error("expected `width`, `height`, `min_width`, `min_height`, `max_width`, `max_height` or `ratio`"));
                }
                Ok(())
            })?;
            Check::new(name, quote!(#v::dimensions(value, #v::Dimensions { #(#limits,)* ..::core::default::Default::default() })))
        }
        _ => return Ok(None),
    };
    Ok(Some(check))
}

fn number(expr: &Expr) -> syn::Result<(TokenStream, String)> {
    match expr {
        Expr::Lit(l) => match &l.lit {
            Lit::Int(i) => Ok((quote!((#i as f64)), i.base10_digits().to_string())),
            Lit::Float(f) => Ok((quote!((#f as f64)), f.base10_digits().to_string())),
            _ => Err(syn::Error::new_spanned(expr, "expected a number")),
        },
        Expr::Unary(u) => {
            let (_, s) = number(&u.expr)?;
            Ok((quote!((#expr as f64)), format!("-{s}")))
        }
        _ => Err(syn::Error::new_spanned(expr, "expected a number literal")),
    }
}

/// Statements turning validation rules into schema constraints on `s`.
fn schema_rules(r: &Rules) -> TokenStream {
    let oa = quote!(::chyabrung::openapi);
    let mut out = Vec::new();
    if r.min.is_some() || r.max.is_some() {
        let opt = |v: &Option<(TokenStream, String)>| match v {
            Some((n, _)) => quote!(::core::option::Option::Some(#n)),
            None => quote!(::core::option::Option::None),
        };
        let (min, max) = (opt(&r.min), opt(&r.max));
        out.push(quote!(let s = #oa::constrain(s, #min, #max);));
    }
    let mut set = |k: &str, v: TokenStream| out.push(quote!(let s = #oa::annotate(s, #k, ::chyabrung::serde_json::json!(#v));));
    if r.email {
        set("format", quote!("email"));
    }
    if r.url {
        set("format", quote!("uri"));
    }
    if let Some(re) = &r.regex {
        set("pattern", quote!(#re));
    }
    if r.date {
        set("format", quote!("date"));
    }
    if r.datetime {
        set("format", quote!("date-time"));
    }
    if !r.one_of.is_empty() {
        let values = &r.one_of;
        out.push(quote!(let s = #oa::one_of(s, ::chyabrung::serde_json::json!([#(#values),*]));));
    }
    if let Some((min, _)) = &r.password {
        out.push(quote!(let s = #oa::constrain(s, ::core::option::Option::Some(#min as f64), ::core::option::Option::None);));
    }
    out.extend(r.schema.iter().cloned());
    if let Some(each) = &r.each {
        let rules = schema_rules(each);
        out.push(quote!(let s = #oa::each(s, |s| { #rules s });));
    }
    quote!(#(#out)*)
}

fn parse_rules(field: &syn::Field) -> syn::Result<Rules> {
    let mut r = Rules::default();
    for attr in field.attrs.iter().filter(|a| a.path().is_ident("validate")) {
        attr.parse_nested_meta(|meta| parse_rule(&mut r, meta))?;
    }
    Ok(r)
}

fn parse_rule(r: &mut Rules, meta: ParseNestedMeta) -> syn::Result<()> {
    let p = &meta.path;
    if p.is_ident("required") {
        r.required = true;
    } else if p.is_ident("email") {
        r.email = true;
    } else if p.is_ident("url") {
        r.url = true;
    } else if p.is_ident("nested") {
        r.nested = true;
    } else if p.is_ident("min") {
        r.min = Some(number(&meta.value()?.parse::<Expr>()?)?);
    } else if p.is_ident("max") {
        r.max = Some(number(&meta.value()?.parse::<Expr>()?)?);
    } else if p.is_ident("length") {
        meta.parse_nested_meta(|inner| {
            if inner.path.is_ident("min") {
                r.min = Some(number(&inner.value()?.parse::<Expr>()?)?);
            } else if inner.path.is_ident("max") {
                r.max = Some(number(&inner.value()?.parse::<Expr>()?)?);
            } else {
                return Err(inner.error("expected `min` or `max`"));
            }
            Ok(())
        })?;
    } else if p.is_ident("regex") {
        r.regex = Some(meta.value()?.parse()?);
    } else if p.is_ident("custom") {
        let s: LitStr = meta.value()?.parse()?;
        r.custom.push(s.parse()?);
    } else if p.is_ident("image") {
        r.image = true;
    } else if p.is_ident("extensions") {
        r.extensions = Some(meta.value()?.parse()?);
    } else if p.is_ident("min_kilobytes") {
        r.min_kilobytes = Some(meta.value()?.parse()?);
    } else if p.is_ident("max_kilobytes") {
        r.max_kilobytes = Some(meta.value()?.parse()?);
    } else if p.is_ident("label") {
        r.label = Some(meta.value()?.parse()?);
    } else if p.is_ident("date") {
        r.date = true;
    } else if p.is_ident("datetime") {
        r.datetime = true;
    } else if p.is_ident("timezone") {
        r.timezone = true;
    } else if p.is_ident("date_format") {
        let format;
        syn::parenthesized!(format in meta.input);
        r.date_format = Some(format.parse()?);
    } else if let Some(rule) = AGAINST.iter().find(|rule| p.is_ident(rule.0)) {
        if !meta.input.peek(syn::token::Paren) {
            return Err(meta.error(format!("name the field to compare with: `{}(starts_on)`", rule.0)));
        }
        let other;
        syn::parenthesized!(other in meta.input);
        r.against.push((rule, other.parse()?));
    } else if let Some(rule) = TODAY.iter().find(|rule| p.is_ident(rule.0)) {
        r.today.push(rule);
    } else if p.is_ident("confirmed") {
        r.confirmed = Some(syn::spanned::Spanned::span(p));
    } else if p.is_ident("one_of") {
        let list;
        syn::parenthesized!(list in meta.input);
        r.one_of = literals(&list)?;
    } else if p.is_ident("required_if") {
        let content;
        syn::parenthesized!(content in meta.input);
        let other: syn::Ident = content.parse()?;
        content.parse::<syn::Token![,]>()?;
        r.required_if.push((other, literals(&content)?));
    } else if p.is_ident("unique") || p.is_ident("exists") {
        if !meta.input.peek(syn::token::Paren) {
            return Err(meta.error("name the table and the column: `(\"users\", \"email\")`"));
        }
        let content;
        syn::parenthesized!(content in meta.input);
        r.database.push(database_rule(&content, p.is_ident("unique"))?);
    } else if p.is_ident("message") {
        r.message = Some(meta.value()?.parse()?);
    } else if p.is_ident("current_password") {
        let (table, column) = if meta.input.peek(syn::token::Paren) {
            let (table, column, _) = inside(&meta, "", |input| database_rule(input, false))?;
            (table, column)
        } else {
            let span = syn::spanned::Spanned::span(p);
            (LitStr::new("users", span), LitStr::new("password_hash", span))
        };
        r.database.push((table, column, quote!(::chyabrung::validation::DatabaseRuleKind::CurrentPassword)));
    } else if p.is_ident("password") {
        let (mut min, mut needs) = (8, [false; 4]);
        if meta.input.peek(syn::token::Paren) {
            meta.parse_nested_meta(|inner| {
                if inner.path.is_ident("min") {
                    min = whole(&inner)?;
                } else if let Some(i) = PASSWORD.iter().position(|n| inner.path.is_ident(n)) {
                    needs[i] = true;
                } else {
                    return Err(inner.error("expected `min = 10`, `letters`, `mixed_case`, `numbers` or `symbols`"));
                }
                Ok(())
            })?;
        }
        r.password = Some((min, needs));
    } else if p.is_ident("each") {
        if !meta.input.peek(syn::token::Paren) {
            return Err(meta.error("name the rules for the items: `each(email)`"));
        }
        let mut each = Rules::default();
        meta.parse_nested_meta(|inner| {
            if ["each", "nested", "confirmed", "unique", "exists", "current_password", "label"].iter().any(|n| inner.path.is_ident(n)) {
                return Err(inner.error("this one goes on the field itself, not in `each`"));
            }
            parse_rule(&mut each, inner)
        })?;
        r.each = Some(Box::new(each));
    } else if let Some(check) = parse_check(&p.get_ident().map(ToString::to_string).unwrap_or_default(), &meta, &mut r.schema)? {
        r.checks.push(check);
    } else {
        return Err(meta.error(format!("unknown validation rule; expected one of: {NAMES}")));
    }
    Ok(())
}

/// `#[validate(authorize(PostPolicy::update, route("post")))]` on the struct:
/// the statements checking it, given `req`.
fn parse_authorize(input: &DeriveInput) -> syn::Result<Option<TokenStream>> {
    let mut found = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("validate")) {
        attr.parse_nested_meta(|meta| {
            if !meta.path.is_ident("authorize") {
                return Err(meta.error("expected `authorize(PostPolicy::update, route)`; other rules go on the fields"));
            }
            if found.is_some() {
                return Err(meta.error("only one `authorize` per input type"));
            }
            let content;
            syn::parenthesized!(content in meta.input);
            let ability: syn::Path = content.parse()?;
            let mut records = Vec::new();
            while !content.is_empty() {
                content.parse::<syn::Token![,]>()?;
                if content.is_empty() {
                    break;
                }
                let word: syn::Ident = content.parse()?;
                if word != "route" {
                    return Err(syn::Error::new(word.span(), "expected `route` or `route(\"post\")`, the record named by the URL"));
                }
                if content.peek(syn::token::Paren) {
                    let inner;
                    syn::parenthesized!(inner in content);
                    let name: LitStr = inner.parse()?;
                    records.push(quote!(::chyabrung::auth::policy::route_record(&parts, #name).await?));
                } else {
                    records.push(quote!(::chyabrung::auth::policy::route_argument(&mut parts).await?));
                }
            }
            let names: Vec<_> = (0..records.len()).map(|i| quote::format_ident!("record{i}")).collect();
            let args = if names.len() == 1 { quote!(#(&#names)*) } else { quote!((#(&#names),*)) };
            found = Some(quote! {
                #[allow(unused_mut)]
                let (mut parts, body) = req.into_parts();
                #(let #names = #records;)*
                ::chyabrung::auth::policy::authorize_input(&parts, #ability, #args).await?;
                let req = ::chyabrung::Request::from_parts(parts, body);
            });
            Ok(())
        })?;
    }
    if found.is_some() && !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&input.generics, "`authorize` does not work on generic input types"));
    }
    Ok(found)
}

/// Whether a type mentions `UploadedFile` (`Option<UploadedFile>` too).
fn contains_file(token: proc_macro2::TokenTree) -> bool {
    match token {
        proc_macro2::TokenTree::Ident(i) => i == "UploadedFile",
        proc_macro2::TokenTree::Group(g) => g.stream().into_iter().any(contains_file),
        _ => false,
    }
}

pub fn expand(input: DeriveInput) -> syn::Result<TokenStream> {
    let authorize = parse_authorize(&input)?;
    let name = &input.ident;
    let (impl_g, ty_g, where_c) = input.generics.split_for_impl();
    let fields = match &input.data {
        Data::Struct(s) => match &s.fields {
            Fields::Named(n) => &n.named,
            _ => return Err(syn::Error::new_spanned(name, "#[derive(Validate)] requires named fields")),
        },
        _ => return Err(syn::Error::new_spanned(name, "#[derive(Validate)] only supports structs")),
    };
    let v = quote!(::chyabrung::validation);
    let mut checks = Vec::new();
    let mut database = Vec::new();
    let all_rules = fields.iter().map(parse_rules).collect::<syn::Result<Vec<_>>>()?;
    let key_of = |ident: &syn::Ident| ident.to_string().trim_start_matches("r#").to_string();
    let label_of = |ident: &syn::Ident, rules: &Rules| rules.label.as_ref().map_or_else(|| key_of(ident).replace('_', " "), LitStr::value);
    let read_date = |value: &TokenStream, rules: &Rules| {
        let format = match &rules.date_format {
            Some(f) => quote!(::core::option::Option::Some(#f)),
            None => quote!(::core::option::Option::None),
        };
        quote!((#value).as_date(#format))
    };
    for (f, rules) in fields.iter().zip(&all_rules) {
        let Some(ident) = &f.ident else { continue };
        let key = key_of(ident);
        let label = label_of(ident, rules);
        // The field, then its items for `each`. `value` is a reference to
        // what is checked, `at` names it in the errors.
        let mut parts = vec![(rules, quote!(&self.#ident), quote!(#key))];
        parts.extend(rules.each.as_deref().map(|each| (each, quote!(item), quote!(at.clone()))));
        for (rules, value, at) in parts {
            let start = checks.len();
            // The message of a rule, with the values it names besides the field.
            let msg = |rule: TokenStream, values: TokenStream| -> TokenStream {
                match &rules.message {
                    Some(m) => quote!(#v::rules::own_message(#m)),
                    None => quote!(#v::rules::message(#rule, #key, #label, &[#values])),
                }
            };
            let other_field = |other: &syn::Ident| {
                let found = fields.iter().zip(&all_rules).find(|(f, _)| f.ident.as_ref() == Some(other));
                let Some((_, rules)) = found else {
                    return Err(syn::Error::new(other.span(), format!("there is no field `{other}` to compare with")));
                };
                let (key, label) = (key_of(other), label_of(other, rules));
                Ok((rules, quote!(&#v::rules::field_name(#key, #label))))
            };
            if rules.required {
                let m = msg(quote!("required"), quote!());
                checks.push(quote! {
                    if !(#value).is_present() { errors.add(#at, #m); }
                });
            }
            for (other, values) in &rules.required_if {
                let (_, name) = other_field(other)?;
                let values = values.iter().map(literal_text).collect::<syn::Result<Vec<_>>>()?;
                let list = values.join(", ");
                let m = msg(quote!("required_if"), quote!(("other", #name), ("value", #list)));
                checks.push(quote! {
                    if !(#value).is_present() && #v::rules::has_value(&self.#other, &[#(#values),*]) { errors.add(#at, #m); }
                });
            }
            if let Some(span) = rules.confirmed {
                let other = quote::format_ident!("{key}_confirmation", span = span);
                if !fields.iter().any(|f| f.ident.as_ref() == Some(&other)) {
                    return Err(syn::Error::new(
                        span,
                        format!("`confirmed` compares with a field `{other}`: add `pub {other}: String` to the struct"),
                    ));
                }
                let m = msg(quote!("confirmed"), quote!());
                checks.push(quote! {
                    if (#value).as_str_opt().unwrap_or_default() != self.#other.as_str_opt().unwrap_or_default() { errors.add(#at, #m); }
                });
            }
            if !rules.one_of.is_empty() {
                let values = rules.one_of.iter().map(literal_text).collect::<syn::Result<Vec<_>>>()?;
                let list = values.join(", ");
                let m = msg(quote!("one_of"), quote!(("values", #list)));
                checks.push(quote! {
                    if !#v::rules::one_of(#value, &[#(#values),*]) { errors.add(#at, #m); }
                });
            }
            for (table, column, kind) in &rules.database {
                let message = match &rules.message {
                    Some(m) => quote!(::core::option::Option::Some(#m)),
                    None => quote!(::core::option::Option::None),
                };
                database.push(quote! {
                    all.push(#v::DatabaseRule {
                        field: ::std::string::String::from(#key),
                        table: #table,
                        column: #column,
                        values: #v::rules::Scalars::scalars(#value),
                        kind: #kind,
                        label: #label,
                        message: #message,
                    });
                });
            }
            if let Some((n, s)) = &rules.min {
                let m = msg(quote!(&::std::format!("min.{}", (#value).unit())), quote!(("min", #s)));
                checks.push(quote! {
                    if let ::std::option::Option::Some(n) = (#value).measure() {
                        if n < #n { errors.add(#at, #m); }
                    }
                });
            }
            if let Some((n, s)) = &rules.max {
                let m = msg(quote!(&::std::format!("max.{}", (#value).unit())), quote!(("max", #s)));
                checks.push(quote! {
                    if let ::std::option::Option::Some(n) = (#value).measure() {
                        if n > #n { errors.add(#at, #m); }
                    }
                });
            }
            if rules.email {
                let m = msg(quote!("email"), quote!());
                checks.push(quote! {
                    if let ::std::option::Option::Some(s) = (#value).as_str_opt() {
                        if !s.is_empty() && !#v::rules::email(s) { errors.add(#at, #m); }
                    }
                });
            }
            if rules.url {
                let m = msg(quote!("url"), quote!());
                checks.push(quote! {
                    if let ::std::option::Option::Some(s) = (#value).as_str_opt() {
                        if !s.is_empty() && !#v::rules::url(s) { errors.add(#at, #m); }
                    }
                });
            }
            if let Some(re) = &rules.regex {
                let m = msg(quote!("regex"), quote!());
                checks.push(quote! {
                    {
                        static RE: ::std::sync::OnceLock<::std::option::Option<#v::rules::RegexType>> =
                            ::std::sync::OnceLock::new();
                        if let ::std::option::Option::Some(s) = (#value).as_str_opt() {
                            if !s.is_empty() && !#v::rules::regex_match(&RE, #re, s) { errors.add(#at, #m); }
                        }
                    }
                });
            }
            let mut date_rule = |passes: TokenStream, rule: &str, values: TokenStream| {
                let m = msg(quote!(#rule), values);
                checks.push(quote! {
                    if !#passes { errors.add(#at, #m); }
                });
            };
            if rules.date {
                date_rule(quote!(#v::rules::date(#value)), "date", quote!());
            }
            if rules.datetime {
                date_rule(quote!(#v::rules::datetime(#value)), "datetime", quote!());
            }
            if let Some(format) = &rules.date_format {
                date_rule(quote!(#v::rules::date_format(#value, #format)), "date_format", quote!(("format", #format)));
            }
            let this = read_date(&value, rules);
            for (DateRule(rule, test), other) in &rules.against {
                let (other_rules, other_name) = other_field(other)?;
                let (that, test) = (read_date(&quote!(&self.#other), other_rules), test());
                date_rule(quote!(#v::rules::compare_dates(#this, #that, |a, b| #test)), rule, quote!(("other", #other_name)));
            }
            for DateRule(rule, test) in &rules.today {
                let test = test();
                date_rule(quote!(#v::rules::compare_with_today(#this, |a, b| #test)), rule, quote!());
            }
            if rules.timezone {
                let m = msg(quote!("timezone"), quote!());
                checks.push(quote! {
                    if let ::std::option::Option::Some(s) = (#value).as_str_opt() {
                        if !s.is_empty() && !#v::rules::timezone(s) { errors.add(#at, #m); }
                    }
                });
            }
            let mut file_rule = |test: TokenStream, rule: &str, values: TokenStream| {
                let m = msg(quote!(#rule), values);
                checks.push(quote! {
                    if (#value).files().into_iter().any(|file| #test) { errors.add(#at, #m); }
                });
            };
            if rules.image {
                file_rule(quote!(!file.is_image()), "image", quote!());
            }
            if let Some(list) = &rules.extensions {
                let allowed: Vec<String> =
                    list.value().split(',').map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase()).filter(|e| !e.is_empty()).collect();
                if allowed.is_empty() {
                    return Err(syn::Error::new_spanned(list, "list the allowed extensions, like `extensions = \"pdf, docx\"`"));
                }
                let names = allowed.join(", ");
                let allowed = allowed.iter().map(|e| if e == "jpeg" { "jpg" } else { e.as_str() });
                file_rule(quote!(!file.extension().is_some_and(|e| [#(#allowed),*].contains(&e))), "extensions", quote!(("values", #names)));
            }
            if let Some(n) = &rules.min_kilobytes {
                let size = n.base10_digits();
                file_rule(quote!(file.size() < #n * 1024), "min_kilobytes", quote!(("min", #size)));
            }
            if let Some(n) = &rules.max_kilobytes {
                let size = n.base10_digits();
                file_rule(quote!(file.size() > #n * 1024), "max_kilobytes", quote!(("max", #size)));
            }
            for c in &rules.custom {
                let over = rules.message.as_ref().map(|m| quote!(let e = #v::rules::own_message(#m);));
                checks.push(quote! {
                    if let ::std::result::Result::Err(e) = #c(#value) {
                        #over
                        errors.add(#at, e);
                    }
                });
            }
            if rules.nested {
                checks.push(quote! {
                    if let ::std::result::Result::Err(e) = #v::Validate::validate(#value) {
                        errors.merge_nested(#key, e);
                    }
                });
                database.push(quote!(#v::nest_rules(&mut all, #key, #v::Validate::database_rules(#value));));
            }
            if let Some((min, needs)) = &rules.password {
                let [letters, mixed_case, numbers, symbols] = needs;
                let text = min.to_string();
                let m = msg(quote!(rule), quote!(("min", #text)));
                // One message of its own is enough, however many are broken.
                let first = rules.message.as_ref().map(|_| quote!(.take(1)));
                checks.push(quote! {
                if let ::std::option::Option::Some(s) = (#value).as_str_opt() {
                    for rule in #v::rules::weak_password(s, #min, #letters, #mixed_case, #numbers, #symbols).into_iter()#first { errors.add(#at, #m); }
                }
            });
            }
            for Check { message, values, others: (word, others), passes } in &rules.checks {
                let names = others.iter().map(|o| other_field(o).map(|(_, name)| name)).collect::<syn::Result<Vec<_>>>()?;
                let named = (!names.is_empty()).then(|| quote!((#word, &[#((#names).as_str()),*].join(", ")),));
                let m = msg(message.clone(), quote!(#named #values));
                checks.push(quote! {
                    {
                        let value = #value;
                        if !(#passes) { errors.add(#at, #m); }
                    }
                });
            }
            // The last part: these are the checks of one item.
            if at.to_string() != quote!(#key).to_string() {
                let inner = checks.split_off(start);
                checks.push(quote! {
                    for (i, item) in #v::rules::Items::items(&self.#ident).iter().enumerate() {
                        let at = ::std::format!("{}.{i}", #key);
                        #(#inner)*
                    }
                });
            }
        }
    }
    // OpenAPI schema with the rules as constraints (so `ToSchema` and `Model`
    // step aside when a field has `#[validate]` rules).
    let schema_impl = {
        // The rules parsed without error above, so `unwrap_or_default` never hides one.
        crate::openapi::derive_schema(&input, crate::openapi::Side::Input, |f| parse_rules(f).map(|r| schema_rules(&r)).unwrap_or_default())?
    };
    // Input types work as handler arguments (`async fn store(input: PostRequest)`):
    // read from the query or body, validated, and described in the API docs.
    let has_file = fields.iter().any(|f| {
        let ty = &f.ty;
        quote!(#ty).into_iter().any(contains_file)
    });
    let content_type = if has_file { "multipart/form-data" } else { "application/json" };
    let input_impl = if input.generics.params.is_empty() {
        quote! {
            impl ::chyabrung::FromRequest<#v::ViaInput> for #name {
                async fn from_request(req: ::chyabrung::Request) -> ::chyabrung::Result<Self> {
                    #authorize
                    #v::read_input::<Self>(req).await
                }
            }

            impl ::chyabrung::openapi::DescribeArg for #name {
                fn describe_arg(d: ::chyabrung::openapi::RouteDoc, method: &str) -> ::chyabrung::openapi::RouteDoc {
                    let d = d.validated();
                    match method {
                        "GET" | "HEAD" | "DELETE" | "OPTIONS" => d.query(<Self as ::chyabrung::openapi::ToSchema>::schema),
                        _ => d.body(#content_type, ::core::option::Option::Some(<Self as ::chyabrung::openapi::ToSchema>::schema)),
                    }
                }
            }
        }
    } else {
        quote!()
    };
    let labels = fields.iter().zip(&all_rules).filter_map(|(f, r)| {
        let (key, label) = (key_of(f.ident.as_ref()?), r.label.as_ref()?);
        Some(quote!(#key => ::core::option::Option::Some(#label),))
    });
    let labels: Vec<_> = labels.collect();
    let labels = (!labels.is_empty()).then(|| {
        quote! {
            fn label(field: &str) -> ::core::option::Option<&'static str> {
                match field {
                    #(#labels)*
                    _ => ::core::option::Option::None,
                }
            }
        }
    });
    let database_rules = (!database.is_empty()).then(|| {
        quote! {
            fn database_rules(&self) -> ::std::vec::Vec<#v::DatabaseRule> {
                let mut all = ::std::vec::Vec::new();
                #(#database)*
                all
            }
        }
    });
    Ok(quote! {
        #schema_impl
        #input_impl

        impl #impl_g #v::Validate for #name #ty_g #where_c {
            #[allow(unused_imports)]
            fn validate(&self) -> ::std::result::Result<(), #v::ValidationErrors> {
                use #v::rules::{AsDate as _, AsStrOpt as _, Files as _, Measure as _, Presence as _};
                let mut errors = #v::ValidationErrors::new();
                #(#checks)*
                errors.into_result()
            }

            #database_rules
            #labels
        }
    })
}
