//! A segment tree that matches paths to routes.
//!
//! A pattern is made of segments: `users` matches itself, `:id` matches any
//! one segment and `*path` matches the rest of the path. Where several fit,
//! a literal beats a parameter, which beats a wildcard, and the search falls
//! back if the better choice leads nowhere. So `/users/new` and `/users/:id`
//! can live side by side.

use crate::http::Method;

/// What a route leads to: its pattern and its handlers, by index.
#[derive(Clone, Debug)]
pub struct Route {
    pub pattern: String,
    pub chain: Vec<usize>,
}

#[derive(Debug, Default)]
struct Node {
    statics: Vec<(String, Node)>,
    param: Option<(String, Box<Node>)>,
    wildcard: Option<(String, Route)>,
    route: Option<Route>,
}

/// The routes of every method.
#[derive(Debug, Default)]
pub struct Router {
    trees: Vec<(Method, Node)>,
}

/// A route that matched, with the values of its parameters.
pub struct Found<'a> {
    pub route: &'a Route,
    pub params: Vec<(String, String)>,
}

fn segments(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// Joins a group's prefix and a route's path into one clean pattern.
pub fn join_paths(prefix: &str, path: &str) -> String {
    let mut out = String::new();
    for segment in segments(prefix).into_iter().chain(segments(path)) {
        out.push('/');
        out.push_str(segment);
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

fn decode_param(segment: &str) -> String {
    // The path was decoded before routing, except for an encoded `/`, which
    // only a parameter's value gets back.
    segment.replace("%2F", "/").replace("%2f", "/")
}

impl Router {
    pub fn new() -> Router {
        Router { trees: Vec::new() }
    }

    fn tree_mut(&mut self, method: Method) -> &mut Node {
        let index = match self.trees.iter().position(|(m, _)| *m == method) {
            Some(index) => index,
            None => {
                self.trees.push((method, Node::default()));
                self.trees.len() - 1
            }
        };
        &mut self.trees[index].1
    }

    fn tree(&self, method: Method) -> Option<&Node> {
        self.trees
            .iter()
            .find(|(m, _)| *m == method)
            .map(|(_, node)| node)
    }

    /// Adds a route. It panics on a pattern that conflicts with an earlier one,
    /// since that is a mistake in the program, found as it starts.
    pub fn add(&mut self, method: Method, pattern: &str, chain: Vec<usize>) {
        let clean = join_paths("", pattern);
        let parts = segments(clean.as_str());
        let route = Route {
            pattern: clean.clone(),
            chain,
        };
        let mut node = self.tree_mut(method);
        for (index, part) in parts.iter().enumerate() {
            if let Some(name) = part.strip_prefix('*') {
                if index + 1 != parts.len() {
                    panic!(
                        "rattle-web: in {}, a wildcard must be the last segment",
                        clean
                    );
                }
                if name.is_empty() {
                    panic!(
                        "rattle-web: in {}, a wildcard needs a name, as *path",
                        clean
                    );
                }
                if node.wildcard.is_some() {
                    panic!("rattle-web: {} {} is already routed", method, clean);
                }
                node.wildcard = Some((name.to_string(), route));
                return;
            }
            if let Some(name) = part.strip_prefix(':') {
                if name.is_empty() {
                    panic!("rattle-web: in {}, a parameter needs a name, as :id", clean);
                }
                if let Some((existing, _)) = &node.param {
                    if existing.as_str() != name {
                        panic!(
                            "rattle-web: in {}, :{} conflicts with :{} at the same place in another route",
                            clean, name, existing
                        );
                    }
                } else {
                    node.param = Some((name.to_string(), Box::new(Node::default())));
                }
                node = match &mut node.param {
                    Some((_, child)) => child,
                    None => unreachable!(),
                };
                continue;
            }
            let position = node
                .statics
                .iter()
                .position(|(segment, _)| segment.as_str() == *part);
            let position = match position {
                Some(position) => position,
                None => {
                    node.statics.push((part.to_string(), Node::default()));
                    node.statics.len() - 1
                }
            };
            node = &mut node.statics[position].1;
        }
        if node.route.is_some() {
            panic!("rattle-web: {} {} is already routed", method, clean);
        }
        node.route = Some(route);
    }

    /// Finds the route for a method and a path.
    pub fn find(&self, method: Method, path: &str) -> Option<Found<'_>> {
        let tree = self.tree(method)?;
        let parts = segments(path);
        let mut params = Vec::new();
        let route = find_in(tree, parts.as_slice(), &mut params)?;
        Some(Found { route, params })
    }

    /// The methods that have a route for this path, for `405` and `Allow`.
    pub fn allowed(&self, path: &str) -> Vec<Method> {
        let parts = segments(path);
        let mut methods = Vec::new();
        for (method, tree) in self.trees.iter() {
            let mut params = Vec::new();
            if find_in(tree, parts.as_slice(), &mut params).is_some() {
                methods.push(*method);
            }
        }
        methods
    }

    /// Every route, as `(method, pattern)`, for listing at startup.
    pub fn routes(&self) -> Vec<(Method, String)> {
        let mut out = Vec::new();
        for (method, tree) in self.trees.iter() {
            collect(tree, *method, &mut out);
        }
        out
    }
}

fn collect(node: &Node, method: Method, out: &mut Vec<(Method, String)>) {
    if let Some(route) = &node.route {
        out.push((method, route.pattern.clone()));
    }
    for (_, child) in node.statics.iter() {
        collect(child, method, out);
    }
    if let Some((_, child)) = &node.param {
        collect(child, method, out);
    }
    if let Some((_, route)) = &node.wildcard {
        out.push((method, route.pattern.clone()));
    }
}

fn find_in<'a>(
    node: &'a Node,
    parts: &[&str],
    params: &mut Vec<(String, String)>,
) -> Option<&'a Route> {
    if parts.is_empty() {
        if let Some(route) = &node.route {
            return Some(route);
        }
        // `/files/*path` also matches `/files`, with an empty path.
        if let Some((name, route)) = &node.wildcard {
            params.push((name.clone(), String::new()));
            return Some(route);
        }
        return None;
    }
    let head = parts[0];
    for (segment, child) in node.statics.iter() {
        if segment.as_str() == head {
            if let Some(route) = find_in(child, &parts[1..], params) {
                return Some(route);
            }
        }
    }
    if let Some((name, child)) = &node.param {
        let mark = params.len();
        params.push((name.clone(), decode_param(head)));
        if let Some(route) = find_in(child, &parts[1..], params) {
            return Some(route);
        }
        params.truncate(mark);
    }
    if let Some((name, route)) = &node.wildcard {
        let rest: Vec<String> = parts.iter().map(|part| decode_param(part)).collect();
        params.push((name.clone(), rest.join("/")));
        return Some(route);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn router() -> Router {
        let mut router = Router::new();
        router.add(Method::Get, "/", vec![0]);
        router.add(Method::Get, "/users", vec![1]);
        router.add(Method::Get, "/users/new", vec![2]);
        router.add(Method::Get, "/users/:id", vec![3]);
        router.add(Method::Get, "/users/:id/posts/:post", vec![4]);
        router.add(Method::Get, "/static/*path", vec![5]);
        router.add(Method::Post, "/users", vec![6]);
        router
    }

    fn find(
        router: &Router,
        method: Method,
        path: &str,
    ) -> Option<(Vec<usize>, Vec<(String, String)>)> {
        router
            .find(method, path)
            .map(|found| (found.route.chain.clone(), found.params))
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn matches_in_priority_order() {
        let router = router();
        assert_eq!(find(&router, Method::Get, "/"), Some((vec![0], vec![])));
        assert_eq!(
            find(&router, Method::Get, "/users/"),
            Some((vec![1], vec![]))
        );
        assert_eq!(
            find(&router, Method::Get, "/users/new"),
            Some((vec![2], vec![]))
        );
        assert_eq!(
            find(&router, Method::Get, "/users/42"),
            Some((vec![3], pairs(&[("id", "42")])))
        );
        assert_eq!(
            find(&router, Method::Get, "/users/7/posts/9"),
            Some((vec![4], pairs(&[("id", "7"), ("post", "9")])))
        );
        assert_eq!(
            find(&router, Method::Get, "/static/css/app.css"),
            Some((vec![5], pairs(&[("path", "css/app.css")])))
        );
        assert_eq!(
            find(&router, Method::Get, "/static"),
            Some((vec![5], pairs(&[("path", "")])))
        );
        assert_eq!(find(&router, Method::Get, "/nope"), None);
        assert_eq!(find(&router, Method::Delete, "/users"), None);
    }

    #[test]
    fn backtracks_from_literals() {
        let mut router = Router::new();
        router.add(Method::Get, "/a/b/c", vec![0]);
        router.add(Method::Get, "/a/:x/d", vec![1]);
        assert_eq!(
            find(&router, Method::Get, "/a/b/d"),
            Some((vec![1], pairs(&[("x", "b")])))
        );
    }

    #[test]
    fn decodes_slashes_in_params() {
        let router = router();
        assert_eq!(
            find(&router, Method::Get, "/users/a%2Fb"),
            Some((vec![3], pairs(&[("id", "a/b")])))
        );
    }

    #[test]
    fn lists_allowed_methods() {
        let router = router();
        assert_eq!(router.allowed("/users"), vec![Method::Get, Method::Post]);
        assert!(router.allowed("/missing").is_empty());
    }

    #[test]
    #[should_panic]
    fn refuses_duplicates() {
        let mut router = router();
        router.add(Method::Get, "/users/:id", vec![9]);
    }

    #[test]
    #[should_panic]
    fn refuses_conflicting_params() {
        let mut router = router();
        router.add(Method::Get, "/users/:name/x", vec![9]);
    }

    #[test]
    fn joins_paths() {
        assert_eq!(join_paths("/api/", "/v1//users/"), "/api/v1/users");
        assert_eq!(join_paths("", ""), "/");
    }
}
