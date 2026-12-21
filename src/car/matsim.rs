//! Stream MATSim network XML or XML.gz and resolve original car restriction sequences.
use super::{Link, Router, TimeBins};
use anyhow::{Context, Result, ensure};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

/// Link IDs in the same order as car links in the source file.
pub struct Network {
    pub names: Vec<String>,
    ids: HashMap<String, u32>,
    pub links: Vec<Link>,
    pub prohibited: Vec<Vec<u32>>,
}

/// External link identifiers only, for standalone clients that need string results.
pub struct LinkNames {
    pub names: Vec<String>,
    ids: HashMap<String, u32>,
}

impl LinkNames {
    /// Resolve one external car link ID.
    pub fn id(&self, name: &str) -> Result<u32> {
        lookup(&self.ids, name)
    }
}

fn lookup(ids: &HashMap<String, u32>, name: &str) -> Result<u32> {
    ids.get(name)
        .copied()
        .with_context(|| format!("unknown car link {name}"))
}

fn field(t: &BytesStart<'_>, name: &str) -> Result<Option<String>> {
    t.try_get_attribute(name)?
        .map(|a| Ok(a.normalized_value(Default::default())?.into_owned()))
        .transpose()
}
fn required(t: &BytesStart<'_>, name: &str) -> Result<String> {
    field(t, name)?
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing {name}"))
}

impl Network {
    /// Parse only car-eligible links. Unknown references and malformed restrictions are errors.
    pub fn read(path: &Path) -> Result<Self> {
        let mut reader = Reader::from_reader(crate::pt::readers::xml_input(path)?);
        reader.config_mut().expand_empty_elements = true;
        let mut nodes = HashMap::new();
        let mut excluded = HashSet::new();
        let mut ids = HashMap::new();
        let mut names = Vec::new();
        let mut links = Vec::new();
        let mut rules = Vec::new();
        let mut current = None;
        let mut reading = false;
        let mut text = String::new();
        let mut buf = Vec::new();
        let mut depth = 0usize;
        let mut root = false;
        loop {
            match reader.read_event_into(&mut buf)? {
                Event::Start(t) => {
                    if depth == 0 {
                        ensure!(
                            !root && t.name().as_ref() == "network",
                            "expected one network root"
                        );
                        root = true;
                    }
                    depth += 1;
                    match t.name().as_ref() {
                        "node" => {
                            let id = required(&t, "id")?;
                            let idx = u32::try_from(nodes.len())?;
                            ensure!(nodes.insert(id, idx).is_none(), "duplicate node");
                        }
                        "link" => {
                            let id = required(&t, "id")?;
                            ensure!(
                                !ids.contains_key(&id) && !excluded.contains(&id),
                                "duplicate link {id}"
                            );
                            if field(&t, "modes")?
                                .is_some_and(|s| !s.split(',').any(|m| m.trim() == "car"))
                            {
                                excluded.insert(id);
                            } else {
                                let node = |key| -> Result<u32> {
                                    let name = required(&t, key)?;
                                    nodes
                                        .get(&name)
                                        .copied()
                                        .with_context(|| format!("unknown node {name} on {id}"))
                                };
                                let length: f32 = required(&t, "length")?.parse()?;
                                let speed: f32 = required(&t, "freespeed")?.parse()?;
                                ensure!(
                                    length.is_finite()
                                        && length > 0.
                                        && speed.is_finite()
                                        && speed > 0.,
                                    "invalid length or speed on {id}"
                                );
                                let index = u32::try_from(links.len())?;
                                links.push(Link {
                                    from: node("from")?,
                                    to: node("to")?,
                                    free_flow_s: length / speed,
                                });
                                ids.insert(id.clone(), index);
                                names.push(id);
                                current = Some(index);
                            }
                        }
                        "attribute"
                            if current.is_some()
                                && field(&t, "name")?.as_deref() == Some("disallowedNextLinks") =>
                        {
                            reading = true;
                            text.clear();
                        }
                        _ => {}
                    }
                }
                Event::Text(t) if reading => text.push_str(&t.xml_content(Default::default())),
                Event::CData(t) if reading => text.push_str(&t.xml_content(Default::default())),
                Event::GeneralRef(r) if reading => {
                    text.push_str(&quick_xml::escape::unescape(&format!("&{};", r.as_ref()))?)
                }
                Event::End(t) => {
                    depth = depth.checked_sub(1).context("unexpected closing tag")?;
                    match t.name().as_ref() {
                        "link" => current = None,
                        "attribute" if reading => {
                            reading = false;
                            let mut modes: HashMap<String, Vec<Vec<String>>> =
                                serde_json::from_str(&text)
                                    .context("invalid disallowedNextLinks")?;
                            if let Some(paths) = modes.remove("car") {
                                rules.push((current.context("restriction outside link")?, paths));
                            }
                        }
                        _ => {}
                    }
                }
                Event::Eof => break,
                _ => {}
            }
            buf.clear();
        }
        ensure!(
            depth == 0 && root && !links.is_empty(),
            "truncated network or no car links"
        );
        let mut prohibited = Vec::new();
        for (incoming, paths) in rules {
            for path in paths {
                ensure!(!path.is_empty(), "empty car restriction");
                let mut seq = vec![incoming];
                for id in path {
                    seq.push(
                        *ids.get(&id)
                            .with_context(|| format!("unknown or non-car restricted link {id}"))?,
                    );
                }
                prohibited.push(seq);
            }
        }
        Ok(Self {
            names,
            ids,
            links,
            prohibited,
        })
    }
    /// Resolve an external identifier once, outside the hot query loop.
    pub fn id(&self, name: &str) -> Result<u32> {
        lookup(&self.ids, name)
    }
    /// Consume the standalone import and release all road rows and restriction sequences.
    pub fn into_router(self, bins: TimeBins) -> Result<(Router, LinkNames)> {
        let router = self.router(bins)?;
        Ok((
            router,
            LinkNames {
                names: self.names,
                ids: self.ids,
            },
        ))
    }
    /// Construct a reusable car engine from the resolved network.
    pub fn router(&self, bins: TimeBins) -> Result<Router> {
        Router::new(&self.links, &self.prohibited, bins)
    }
}
