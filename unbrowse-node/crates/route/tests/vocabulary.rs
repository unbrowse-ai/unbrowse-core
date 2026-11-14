//! The operations and sources added after the first list: the caller's value in the site's format, and a table the
//! site's script ships.

use unbrowse_route::expr::Cx;
use unbrowse_route::{At, Clock, Expr, FileFact, Fits, Outcome, Pattern, Why, World};

struct Only(Vec<(String, String)>);

impl World for Only {
    fn slot(&self, name: &str) -> Option<String> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone())
    }
    fn cookie(&self, _: &str) -> Option<String> {
        None
    }
    fn read(&self, _: &str, _: &At) -> Option<String> {
        None
    }
    fn answered(&self, _: &str) -> bool {
        false
    }
    fn fresh(&mut self, id: &str, _: Clock) -> String {
        id.into()
    }
    fn now_ms(&self) -> u64 {
        0
    }
    fn digits(&mut self, n: usize) -> String {
        "0".repeat(n)
    }
    fn file(&self, _: &str, _: FileFact) -> Result<String, String> {
        Err(String::new())
    }
    fn same_site(&self, _: &str, _: &str) -> bool {
        false
    }
}

fn eval(expr: &Expr, slot: &str, value: &str) -> Result<Outcome, Why> {
    expr.eval(&mut Cx { world: &mut Only(vec![(slot.into(), value.into())]), host: None, sent: None })
}

fn slot(name: &str) -> Box<Expr> {
    Box::new(Expr::Slot { name: name.into(), or: None, optional: false })
}

#[test]
fn the_callers_date_is_sent_in_the_sites_format_and_a_value_that_is_no_date_stops_the_call() {
    let way = Expr::Format { of: slot("date"), read: Pattern::Time { form: "{yyyy}-{mm}-{dd}".into() }, write: Pattern::Time { form: "{dd}/{mm}/{yyyy}".into() } };
    assert_eq!(eval(&way, "date", "2026-11-07"), Ok(Outcome::Is("07/11/2026".into())));
    assert!(matches!(eval(&way, "date", "next tuesday"), Err(Why::Unread(_))));
    let said = serde_json::to_value(&way).unwrap();
    assert_eq!(said["op"], "format");
    assert_eq!(serde_json::from_value::<Expr>(said).unwrap(), way, "a format reads back as written");
}

#[test]
fn a_table_the_site_ships_turns_the_callers_word_into_its_code() {
    let rows = vec![serde_json::json!({ "name": "Lisbon", "code": "LIS" }), serde_json::json!({ "name": "Oslo", "code": "OSL" })];
    let way = Expr::Lookup { rows, fits: Fits::Equals { at: "/name".into(), is: slot("city") }, take: "/code".into() };
    assert_eq!(eval(&way, "city", "Oslo"), Ok(Outcome::Is("OSL".into())));
    assert_eq!(eval(&way, "city", "Atlantis"), Err(Why::NotListed("Atlantis".into())), "a word the site does not list stops the call");
    let said = serde_json::to_value(&way).unwrap();
    assert_eq!(serde_json::from_value::<Expr>(said.clone()).unwrap(), way);
    assert_eq!(way.slots(), vec!["city"]);
    // An older node, which does not know the source, reads no body that holds it (`a_body_with_an_expression_this_node_does_not_know_does_not_read`).
    let mut unknown = said;
    unknown["op"] = serde_json::json!("lookup_later");
    assert!(serde_json::from_value::<Expr>(unknown).is_err());
}
