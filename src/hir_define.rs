//! Build-time constants (what bundlers call `define`): TSN_DEFINE is a JSON object, name → string / number / boolean / null.
//! A free name (one no declaration of the program or built-in module gives storage: `declare const __VERSION__: string`)
//! that it lists is that value, in `typeof NAME` too. A name it does not list stays a read of the global object.
use super::*;
use crate::resolve::json::{self, Value as J};
use std::sync::OnceLock;

fn parse(text: &str) -> Result<Vec<(String, J)>, String> {
    let Some(J::Obj(kv)) = json::parse(text) else { return Err("TSN_DEFINE must be a JSON object".into()) };
    for (k, v) in &kv {
        if matches!(v, J::Arr(_) | J::Obj(_)) {
            return Err(format!("TSN_DEFINE: the value of {k} must be a string, a number, a boolean or null"));
        }
        let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        if !k.chars().all(ident) || !k.chars().next().is_some_and(|c| ident(c) && !c.is_numeric()) {
            return Err(format!("TSN_DEFINE: {k:?} is not an identifier"));
        }
    }
    Ok(kv)
}

impl Lower<'_> {
    /// The value TSN_DEFINE gives the free name `n`.
    pub(super) fn defined(&mut self, n: P<Node>) -> Res<Option<EK>> {
        static DEF: OnceLock<Result<Vec<(String, J)>, String>> = OnceLock::new();
        let d = DEF.get_or_init(|| match std::env::var("TSN_DEFINE") {
            Ok(t) if !t.is_empty() => parse(&t),
            _ => Ok(vec![]),
        });
        let kv = match d {
            Ok(kv) => kv,
            Err(e) => return self.err(n, e),
        };
        if kv.is_empty() || crate::nodelib::is_lib_file(self.file) {
            return Ok(None);
        }
        Ok(kv.iter().rev().find(|(k, _)| k == n.text()).map(|(_, v)| match v {
            J::Bool(b) => EK::Bool(*b),
            J::Num(x) => EK::Num(*x),
            J::Str(s) => EK::Str(crate::js_string::cook(s)),
            _ => EK::Null,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn define_values() {
        assert_eq!(parse(r#"{"__A__":"x","b$":1,"C":true,"d":null}"#).unwrap().len(), 4);
        assert!(parse("[]").is_err() && parse("{\"a.b\":1}").is_err() && parse("{\"a\":[1]}").is_err() && parse("{\"1a\":1}").is_err());
    }
}
