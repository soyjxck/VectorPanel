//! Shared INI reader. Only existing, unambiguous, recognized values have
//! editable ranges. No serializer gets to rewrite unrelated text.
use super::{Edit, Mapping};
use anyhow::{Context, Result, ensure};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

type Fields = HashMap<(String, String), Option<Range<usize>>>;

pub(super) struct Ini<'a> {
    text: &'a str,
    sections: HashSet<String>,
    fields: Fields,
}

impl<'a> Ini<'a> {
    pub(super) fn parse(text: &'a str) -> Result<Self> {
        Self::read(text, false)
    }

    pub(super) fn parse_unreal(text: &'a str) -> Result<Self> {
        Self::read(text, true)
    }

    fn read(text: &'a str, unreal: bool) -> Result<Self> {
        ensure!(!text.contains('\0'), "Unsupported INI encoding.");
        let mut fields = Fields::new();
        let mut sections = HashSet::new();
        let mut section = String::new();
        let body = text.strip_prefix('\u{feff}').unwrap_or(text);
        for line in body.split_inclusive('\n') {
            let line = line.strip_suffix('\n').unwrap_or(line);
            let line = line.strip_suffix('\r').unwrap_or(line);
            ensure!(!line.contains('\r'), "Invalid INI line ending.");
            // Unreal can join continued lines. A key on the next physical
            // line may be data belonging to an unrelated option.
            ensure!(
                !unreal || !line.trim_ascii_end().ends_with('\\'),
                "Unsupported INI continuation."
            );
            let content = line
                .split([';', '#'])
                .next()
                .unwrap_or_default()
                .trim_ascii();
            if content.is_empty() {
                continue;
            }
            if content.starts_with('[') {
                let name = content
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .filter(|s| !s.is_empty() && !s.contains(['[', ']']) && s.trim_ascii() == *s)
                    .context("Invalid INI section header.")?;
                section = name.to_ascii_lowercase();
                ensure!(sections.insert(section.clone()), "Duplicate INI section.");
                continue;
            }
            let Some((key, raw)) = content.split_once('=') else {
                continue;
            };
            let value = raw.trim_ascii();
            // Compute the byte offset from the original slice, including whitespace
            // and any multibyte characters before this line.
            let range = text.substr_range(value).context("Invalid INI option.")?;
            let key = key.trim_ascii();
            // Unreal array operators can clear or override a scalar. Treat
            // affected fields as ambiguous even if a plain key is also present.
            if unreal && let Some(name) = key.strip_prefix(['+', '-', '.', '!', '@', '*']) {
                fields.insert(
                    (section.clone(), name.trim_ascii().to_ascii_lowercase()),
                    None,
                );
                continue;
            }
            let key = (section.clone(), key.to_ascii_lowercase());
            fields
                .entry(key)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(range.into()));
        }
        Ok(Self {
            text,
            sections,
            fields,
        })
    }

    pub(super) fn has_section(&self, section: &str) -> bool {
        self.sections.contains(&section.to_ascii_lowercase())
    }

    pub(super) fn value(&self, section: &str, key: &str) -> Option<&'a str> {
        let range = self
            .fields
            .get(&(section.to_ascii_lowercase(), key.to_ascii_lowercase()))?
            .clone()?;
        self.text.get(range)
    }

    pub(super) fn tier(&self, keys: &[Key], options: &[Tier], target: &str) -> Option<Mapping> {
        let values: Vec<_> = keys
            .iter()
            .map(|&(section, key)| self.value(section, key))
            .collect::<Option<_>>()?;
        self.tuple(&values, options, target)
    }

    pub(super) fn tuple(&self, fields: &[&str], options: &[Tier], target: &str) -> Option<Mapping> {
        let text = self.text;
        let ranges: Vec<Range<usize>> = fields
            .iter()
            .map(|field| text.substr_range(field).map(Into::into))
            .collect::<Option<_>>()?;
        let &(current, _) = options.iter().find(|(_, values)| {
            values.len() == ranges.len()
                && ranges
                    .iter()
                    .zip(*values)
                    .all(|(r, v)| same(&text[r.clone()], v))
        })?;
        let &(_, wanted) = options.iter().find(|(label, _)| *label == target)?;
        if wanted.len() != ranges.len() {
            return None;
        }
        let edits = ranges
            .into_iter()
            .zip(wanted)
            .filter_map(|(range, &v)| {
                (!same(&text[range.clone()], v)).then(|| Edit {
                    range,
                    replacement: v.into(),
                })
            })
            .collect();
        Some(Mapping {
            current: current.to_owned(),
            target: target.to_owned(),
            edits,
        })
    }
}
pub(super) type Key = (&'static str, &'static str);
pub(super) type Tier = (&'static str, &'static [&'static str]);

// Compare only canonical decimal spellings (including trailing zeros).
// Never pass a downloaded value or name to the INI writer.
fn same(actual: &str, expected: &str) -> bool {
    fn decimal(s: &str) -> &str {
        if let Some((whole, frac)) = s.split_once('.')
            && !whole.is_empty()
            && !frac.is_empty()
            && whole
                .bytes()
                .chain(frac.bytes())
                .all(|c| c.is_ascii_digit())
        {
            s.trim_end_matches('0').trim_end_matches('.')
        } else {
            s
        }
    }
    actual == expected || (expected.contains('.') && decimal(actual) == decimal(expected))
}
