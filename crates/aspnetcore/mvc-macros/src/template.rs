//! Route templates of controllers: tokens, combination and parameter names.

/// Replaces `[controller]` and `[action]`.
pub fn replace_tokens(template: &str, controller: &str, action: &str) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(at) = rest.find(['[', ']']) {
        out.push_str(&rest[..at]);
        let bracket = &rest[at..at + 1];
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix(bracket) {
            out.push_str(bracket);
            rest = after;
            continue;
        }
        if bracket == "]" {
            return Err("a `]` without `[`; write `]]` for a bracket".to_owned());
        }
        let Some(end) = rest.find(']') else {
            return Err("a `[` without `]`; write `[[` for a bracket".to_owned());
        };
        let token = &rest[..end];
        out.push_str(if token.eq_ignore_ascii_case("controller") {
            controller
        } else if token.eq_ignore_ascii_case("action") {
            action
        } else {
            return Err(format!("unknown token `[{token}]`: expected `[controller]` or `[action]`"));
        });
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// `IsOverridePattern`: whether an action's template replaces the controller's.
pub fn is_rooted(template: &str) -> bool {
    template.starts_with('/') || template.starts_with("~/")
}

/// `AttributeRouteModel.CombineTemplates`
pub fn combine(controller: Option<&str>, action: Option<&str>) -> String {
    let trim = |template: &str| template.strip_prefix('~').unwrap_or(template).trim_matches('/').to_owned();
    match (controller, action) {
        (_, Some(action)) if is_rooted(action) => trim(action),
        (Some(controller), Some(action)) => {
            let (controller, action) = (trim(controller), trim(action));
            if controller.is_empty() || action.is_empty() {
                controller + &action
            } else {
                format!("{controller}/{action}")
            }
        }
        (template, None) | (None, template) => trim(template.unwrap_or_default()),
    }
}

/// The names of the parameters in a template.
pub fn parameters(template: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        rest = &rest[start + 1..];
        if let Some(after) = rest.strip_prefix('{') {
            rest = after;
            continue;
        }
        // The end is a `}` that isn't doubled, as in a constraint's regex.
        let mut end = 0;
        while let Some(at) = rest[end..].find('}') {
            end += at;
            if !rest[end + 1..].starts_with('}') {
                break;
            }
            end += 2;
        }
        let parameter = rest[..end].trim_start_matches('*');
        names.push(parameter.split([':', '=', '?']).next().unwrap_or_default());
        rest = &rest[end..];
    }
    names
}

/// `get_all_async` is `GetAll`, as .NET names methods and routes.
pub fn action_name(method: &str) -> String {
    let method = method.strip_suffix("_async").filter(|name| !name.is_empty()).unwrap_or(method);
    let mut name = String::with_capacity(method.len());
    for word in method.split('_') {
        let mut chars = word.chars();
        name.extend(chars.next().into_iter().flat_map(char::to_uppercase));
        name.push_str(chars.as_str());
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        let replace = |template| replace_tokens(template, "Todos", "GetAll");
        assert_eq!(replace("api/[controller]/[ACTION]").unwrap(), "api/Todos/GetAll");
        assert_eq!(replace("{id:regex(^[[a-z]]$)}/é").unwrap(), "{id:regex(^[a-z]$)}/é");
        for bad in ["[area]", "[controller", "a]"] {
            assert!(replace(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn combining() {
        assert_eq!(combine(Some("api/todos/"), Some("{id}")), "api/todos/{id}");
        assert_eq!(combine(Some("api"), Some("/abs")), "abs");
        assert_eq!(combine(Some("api"), Some("~/abs/")), "abs");
        assert_eq!(combine(Some("api"), Some("")), "api");
        assert_eq!(combine(Some("~/api"), None), "api");
        assert_eq!(combine(None, Some("x")), "x");
        assert_eq!(combine(Some(""), Some("x")), "x");
    }

    #[test]
    fn parameter_names() {
        assert_eq!(parameters("a/{id:int}/{x=1}.{ext?}/{**path}"), ["id", "x", "ext", "path"]);
        assert_eq!(parameters("{code:regex(^\\d{{3}}$)}/{{no}}/{b}"), ["code", "b"]);
        assert!(parameters("a/b").is_empty());
        assert_eq!(parameters("{open"), [""]);
    }

    #[test]
    fn action_names() {
        for (method, name) in
            [("get", "Get"), ("get_all_async", "GetAll"), ("_async", "Async"), ("by_id2", "ById2"), ("async", "Async")]
        {
            assert_eq!(action_name(method), name);
        }
    }
}
