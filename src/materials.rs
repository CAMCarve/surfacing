//! The Material field, filled from Routing's material database, and which of a tool's cutting data
//! fits a material. The same file in CAMCarve's Surfacing, Lightbox Frame, Cabinet Door and Euro
//! Hinge plugins: change it in all four. Nothing here calls SolidCraft.
//!
//! The lookup is Routing's own (`feature-routing`'s `LibTool::cutting_for`): the material's data
//! under any of its names, then the data of the material it cuts like, then data that names no
//! material. Another material's numbers are never a fit, and Routing's G-code export refuses a
//! tool with none.
#![allow(dead_code)] // Each plugin uses the parts its form and tools need.

use serde_json::{Value, json};

/// The field's value for the job's own material: the manifest's default, so a run without the
/// dialog leaves the material as it is.
pub const KEEP: &str = "job";

/// The most choices SolidCraft takes for one field, and the longest hint, bytes.
const MAX_CHOICES: usize = 256;
const HINT_MAX: usize = 1024;

/// The categories in the order Routing lists them.
const CATEGORIES: [&str; 6] = ["wood", "plastic", "metal", "foam", "composite", "other"];

/// Names are the same in any case, as Routing compares them.
fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// A material as the cutting-data lookup sees it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Material {
    /// What the job calls it; empty when the job names none.
    pub name: String,
    /// Every name it goes by, `name` first.
    names: Vec<String>,
    /// The names its cutting data is looked up by: all of them, or `name` alone.
    data_names: Vec<String>,
    /// Every name of the material it cuts like.
    like: Vec<String>,
    /// The database's category; empty when the database doesn't have it.
    pub category: String,
    /// The database's hazard note; empty when it has none.
    pub warning: String,
}

fn entries(database: &Value) -> impl Iterator<Item = &Value> {
    database["materials"].as_array().into_iter().flatten()
}

/// A database entry's name and other names.
fn all_names(m: &Value) -> Vec<String> {
    let others = m["other_names"].as_array().into_iter().flatten();
    std::iter::once(&m["name"]).chain(others).filter_map(Value::as_str).map(String::from).collect()
}

impl Material {
    /// The material called `name` in `database`, a `routing.material.list` reply; one it doesn't
    /// have is known by its name alone.
    pub fn find(name: &str, database: &Value) -> Self {
        let entry = entries(database).find(|m| all_names(m).iter().any(|n| same(n, name)));
        Self::of(name, entry.unwrap_or(&Value::Null), database)
    }

    /// The job's material. `job` is a `routing.list` reply: the design's own copy of the
    /// material is what Routing looks cutting data up by, so it comes before the database's. With no
    /// copy, Routing goes by the name alone, whatever the database says now.
    pub fn of_job(job: &Value, database: &Value) -> Self {
        let name = job["material_name"].as_str().unwrap_or_default();
        let copy = &job["material"];
        if all_names(copy).iter().any(|n| same(n, name)) {
            return Self::of(name, copy, database);
        }
        let found = Self::find(name, database);
        Self { data_names: found.names.first().cloned().into_iter().collect(), like: Vec::new(), ..found }
    }

    fn of(name: &str, entry: &Value, database: &Value) -> Self {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Self::default();
        }
        let mut names = vec![name.clone()];
        names.extend(all_names(entry));
        let like = entry["cuts_like"].as_str().and_then(|id| entries(database).find(|m| m["id"].as_str() == Some(id)));
        let word = |key: &str| entry[key].as_str().unwrap_or_default().trim().to_string();
        Self {
            name,
            data_names: names.clone(),
            names,
            like: like.map(all_names).unwrap_or_default(),
            category: word("category"),
            warning: word("warning"),
        }
    }

    /// Whether the job names one.
    pub fn is_named(&self) -> bool {
        !self.name.is_empty()
    }

    /// Whether `name` is one of its names.
    pub fn is(&self, name: &str) -> bool {
        self.names.iter().any(|n| same(n, name))
    }

    /// The material as a reading.
    pub fn word(&self) -> &str {
        if self.name.is_empty() { "no material named" } else { &self.name }
    }
}

/// The material the form picks, when it isn't the job's: what the run changes the job's to. Blank
/// and [`KEEP`] leave the job's, as does another of its names.
pub fn picked(form: &Value, job: &Material, database: &Value) -> Option<Material> {
    let name = form["material"].as_str().unwrap_or_default().trim();
    (!name.is_empty() && !same(name, KEEP) && !job.is(name)).then(|| Material::find(name, database))
}

/// How a tool's cutting data fits a material.
#[derive(Debug, PartialEq)]
pub enum Fit<'a, T> {
    /// The material's own data, or data that names no material.
    Own(&'a T),
    /// The data of the material it cuts like.
    Like(&'a T),
    /// None for this material: the G-code export refuses the tool.
    Missing,
    /// The tool has no data at all and the job names no material: SolidCraft's defaults.
    Defaults,
}

/// Which of `data` a toolpath reads for `material` on `machine`. `of` gives an entry's material
/// and machine.
pub fn fit<'a, T>(data: &'a [T], of: impl Fn(&T) -> (&str, &str), material: &Material, machine: &str) -> Fit<'a, T> {
    let pick = |wanted: &dyn Fn(&str) -> bool| {
        let mut fits = data.iter().filter(|c| wanted(of(c).0));
        let first = fits.next()?;
        Some(std::iter::once(first).chain(fits).find(|c| of(c).1.eq_ignore_ascii_case(machine)).unwrap_or(first))
    };
    let unnamed = || pick(&|m| m.trim().is_empty());
    if !material.is_named() {
        return unnamed().or_else(|| data.first()).map_or(Fit::Defaults, Fit::Own);
    }
    if let Some(c) = material.data_names.iter().find_map(|n| pick(&|m| same(m, n))) {
        return Fit::Own(c);
    }
    if let Some(c) = material.like.iter().find_map(|n| pick(&|m| same(m, n))) {
        return Fit::Like(c);
    }
    unnamed().map_or(Fit::Missing, Fit::Own)
}

/// Of the tools called `names`, the ones with no cutting data for `material`: a bit the run is yet
/// to add has none. `list` is a `routing.list` reply.
pub fn lacking(names: impl IntoIterator<Item = String>, list: &Value, material: &Material, machine: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let tool = list["tools"].as_array().into_iter().flatten().find(|t| t["name"].as_str() == Some(name.as_str()));
        let data: &[Value] = tool.and_then(|t| t["cutting"].as_array()).map_or(&[], Vec::as_slice);
        let of = |c: &Value| (c["material"].as_str().unwrap_or_default().to_string(), c["machine"].as_str().unwrap_or_default().to_string());
        let keys: Vec<(String, String)> = data.iter().map(of).collect();
        if fit(&keys, |(m, on)| (m, on), material, machine) == Fit::Missing && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The Material field's patch: the database's materials, starting on the job's. `material` is the
/// one the form has picked, and `lacking` the bits the run would cut with that have no cutting data
/// for it.
pub fn field(job: &Material, material: &Material, lacking: &[String], database: &Value) -> Value {
    let mut choices = Vec::new();
    if !job.is_named() {
        choices.push(json!({ "const": KEEP, "title": "No material: the job names none" }));
    } else if !entries(database).any(|m| all_names(m).iter().any(|n| same(n, &job.name))) {
        choices.push(json!({ "const": job.name, "title": format!("{} — not in the material database", job.name) }));
    }
    for category in CATEGORIES {
        let mut group: Vec<&str> = entries(database).filter(|m| m["category"] == category).filter_map(|m| m["name"].as_str()).collect();
        group.sort_by_key(|n| n.to_lowercase());
        for name in group {
            // The job's own word for its material stays, so an untouched form changes nothing.
            let value = if job.is(name) { &job.name } else { name };
            choices.push(json!({ "const": value, "title": name }));
        }
    }
    choices.truncate(MAX_CHOICES);
    let mut hint = match (material.is_named(), material.is(&job.name)) {
        (false, _) => "The job names no material, so its cutting data can't be checked: pick one".to_string(),
        (true, true) => "The job's material".to_string(),
        (true, false) if job.is_named() => format!("Changes the job's material from {}, for every toolpath in the design", job.name),
        (true, false) => "Sets the job's material, for every toolpath in the design".to_string(),
    };
    if material.is_named() && !lacking.is_empty() {
        let tools = lacking.join(", ");
        hint.push_str(&format!(". No cutting data for {}: {tools}. G-code export refuses it until the Tool Database has some", material.name));
    }
    if !material.warning.is_empty() {
        hint.push_str(&format!(". {}", material.warning));
    }
    let mut patch = json!({ "choices": choices, "hint": cap(hint) });
    if job.is_named() {
        // SolidCraft gives this only to a field the user hasn't edited.
        patch["value"] = json!(job.name);
    }
    patch
}

/// What the reply says when the run changed the job's material: which other toolpaths are cut in it
/// too. `ours` tells the run's own toolpaths, made again anyway.
pub fn change_warning(from: &Material, to: &Material, list: &Value, ours: impl Fn(&str) -> bool) -> Option<String> {
    let others: Vec<&str> = list["toolpaths"].as_array().into_iter().flatten().filter_map(|t| t["name"].as_str()).filter(|n| !ours(n)).collect();
    let was = if from.is_named() { format!("it was {}", from.name) } else { "none was named".to_string() };
    let shown = others.iter().take(5).copied().collect::<Vec<_>>().join(", ");
    let more = if others.len() > 5 { format!(" and {} more", others.len() - 5) } else { String::new() };
    (!others.is_empty()).then(|| {
        format!(
            "the job's material is now {} ({was}), and the design's other toolpaths are cut in it too: check {shown}{more} before exporting",
            to.name
        )
    })
}

/// What Routing says of the run's toolpaths' cutting data, from a `routing.list` reply taken after
/// they are made: the tools with none for the job's material, and those using a like one's.
pub fn cutting_warnings(list: &Value, ours: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in list["toolpaths"].as_array().into_iter().flatten().filter(|t| t["name"].as_str().is_some_and(&ours)) {
        let Some(note) = t["cutting_note"].as_str() else { continue };
        let said = if t["cutting_data"] == "missing" {
            format!("{note}: G-code export refuses its toolpaths until the Tool Database (Routing tab) has some")
        } else {
            note.to_string()
        };
        if !out.contains(&said) {
            out.push(said);
        }
    }
    out
}

/// `s` within SolidCraft's limit, cut at a character boundary.
fn cap(mut s: String) -> String {
    if s.len() > HINT_MAX {
        let mut end = HINT_MAX - "…".len();
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push('…');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Value {
        json!({ "materials": [
            { "id": "mdf", "name": "MDF", "category": "wood", "other_names": ["Fibreboard"], "warning": "", "cuts_like": null },
            { "id": "hdf", "name": "HDF", "category": "wood", "other_names": [], "warning": "", "cuts_like": "mdf" },
            { "id": "al", "name": "Aluminium", "category": "metal", "other_names": ["Aluminum"], "warning": "Clear the chips.", "cuts_like": null },
        ]})
    }

    fn named(name: &str) -> Material {
        Material::find(name, &database())
    }

    fn of<'a>(c: &'a (&str, &str, f64)) -> (&'a str, &'a str) {
        (c.0, c.1)
    }

    /// The order Routing looks data up in, and never another material's.
    #[test]
    fn the_lookup_is_routings() {
        let data = [("MDF", "Old", 1.0), ("fibreboard", "Shop", 2.0), ("MDF", "Shop", 3.0)];
        assert_eq!(fit(&data, of, &named("MDF"), "shop"), Fit::Own(&data[2]), "this machine's, under the job's name");
        assert_eq!(fit(&data, of, &named("MDF"), "Other"), Fit::Own(&data[0]), "else any machine's");
        assert_eq!(fit(&data, of, &named("Fibreboard"), "Shop"), Fit::Own(&data[1]), "the job's own word first");
        assert_eq!(fit(&data, of, &named("HDF"), "Shop"), Fit::Like(&data[2]));
        assert_eq!(fit(&data, of, &named("Aluminium"), "Shop"), Fit::Missing);
        assert_eq!(fit(&data, of, &named("Unobtainium"), "Shop"), Fit::Missing);
        let any = [("MDF", "", 1.0), ("", "", 2.0)];
        assert_eq!(fit(&any, of, &named("Aluminium"), ""), Fit::Own(&any[1]), "data that names no material");
        assert_eq!(fit(&data, of, &Material::default(), ""), Fit::Own(&data[0]), "a job that names none takes the first");
        assert_eq!(fit(&[], of, &Material::default(), ""), Fit::Defaults);
        assert_eq!(fit(&[], of, &named("MDF"), ""), Fit::Missing);
    }

    /// The design's copy of its material comes before the database's, as in Routing.
    #[test]
    fn the_jobs_copy_comes_first() {
        let copy = json!({ "material_name": "Ply", "material": { "id": "x", "name": "Birch", "category": "wood", "other_names": ["Ply"], "cuts_like": "mdf" } });
        let m = Material::of_job(&copy, &database());
        assert!(m.is("birch") && m.word() == "Ply");
        let data = [("MDF", "", 1.0)];
        assert_eq!(fit(&data, of, &m, ""), Fit::Like(&data[0]));
        assert_eq!(Material::of_job(&json!({ "material_name": "aluminum", "material": null }), &database()).category, "metal");
        assert!(!Material::of_job(&json!({ "material_name": null }), &database()).is_named());
    }

    /// A design with no copy of its material: Routing looks data up by the name it holds, so the
    /// form must not promise data the export won't find.
    #[test]
    fn without_a_copy_only_the_jobs_name_finds_data() {
        let job = |name: &str| Material::of_job(&json!({ "material_name": name, "material": null }), &database());
        let data = [("MDF", "", 1.0)];
        assert_eq!(fit(&data, of, &job("mdf"), ""), Fit::Own(&data[0]));
        assert_eq!(fit(&data, of, &job("Fibreboard"), ""), Fit::Missing, "another of its names");
        assert_eq!(fit(&data, of, &job("HDF"), ""), Fit::Missing, "what it cuts like");
        // The database still says what it is, and which choice it is.
        assert_eq!(job("Aluminum").warning, "Clear the chips.");
        assert!(job("Fibreboard").is("MDF"));
        // Picked in the form, it gets the database's entry, so the copy comes with it.
        assert_eq!(fit(&data, of, &named("Fibreboard"), ""), Fit::Own(&data[0]));
    }

    #[test]
    fn only_a_different_material_is_a_change() {
        let db = database();
        for same in [json!({}), json!({ "material": "" }), json!({ "material": "job" }), json!({ "material": "fibreboard" })] {
            assert_eq!(picked(&same, &named("MDF"), &db), None, "{same}");
        }
        assert_eq!(picked(&json!({ "material": "Aluminium" }), &named("MDF"), &db), Some(named("Aluminium")));
        assert_eq!(picked(&json!({ "material": "MDF" }), &Material::default(), &db), Some(named("MDF")));
    }

    #[test]
    fn the_field_offers_the_database_and_starts_on_the_jobs() {
        let db = database();
        let job = named("Fibreboard");
        let p = field(&job, &job, &[], &db);
        assert_eq!(p["value"], "Fibreboard");
        let titles: Vec<&str> = p["choices"].as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["HDF", "MDF", "Aluminium"]);
        assert_eq!(p["choices"][1]["const"], "Fibreboard", "the job's own word");
        assert_eq!(p["hint"], "The job's material");

        let p = field(&job, &named("Aluminium"), &["T1".into()], &db);
        let hint = p["hint"].as_str().unwrap();
        assert!(
            hint.contains("from Fibreboard") && hint.contains("No cutting data for Aluminium: T1") && hint.ends_with("Clear the chips."),
            "{hint}"
        );

        let odd = named("Unobtainium");
        assert_eq!(field(&odd, &odd, &[], &db)["choices"][0]["title"], "Unobtainium — not in the material database");
        let none = Material::default();
        let p = field(&none, &none, &["T1".into()], &db);
        assert_eq!(p["choices"][0]["const"], KEEP);
        assert!(p.get("value").is_none() && !p["hint"].as_str().unwrap().contains("No cutting data"));
    }

    #[test]
    fn a_bit_the_design_lacks_has_no_data() {
        let list = json!({ "tools": [
            { "name": "A", "cutting": [{ "material": "MDF", "machine": "" }] },
            { "name": "B", "cutting": [] },
        ]});
        let names = || ["A", "B", "New", "B"].map(String::from);
        assert_eq!(lacking(names(), &list, &named("MDF"), ""), ["B", "New"]);
        assert_eq!(lacking(names(), &list, &named("Aluminium"), ""), ["A", "B", "New"]);
        assert!(lacking(names(), &list, &Material::default(), "").is_empty());
    }

    #[test]
    fn the_warnings_name_the_toolpaths_and_the_tools() {
        let list = json!({ "toolpaths": [
            { "name": "X 1", "cutting_data": "missing", "cutting_note": "Bit has no cutting data for Aluminium" },
            { "name": "X 2", "cutting_data": "missing", "cutting_note": "Bit has no cutting data for Aluminium" },
            { "name": "X 3", "cutting_data": "own", "cutting_note": null },
            { "name": "Sign", "cutting_data": "missing", "cutting_note": "V has no cutting data for Aluminium" },
        ]});
        let ours = |n: &str| n.starts_with("X ");
        let w = change_warning(&named("MDF"), &named("Aluminium"), &list, ours).unwrap();
        assert!(w.contains("now Aluminium (it was MDF)") && w.contains("check Sign before"), "{w}");
        assert_eq!(change_warning(&named("MDF"), &named("Aluminium"), &list, |_| true), None);
        let c = cutting_warnings(&list, ours);
        assert_eq!(c.len(), 1, "{c:?}");
        assert!(c[0].starts_with("Bit has no cutting data for Aluminium: G-code export refuses"));
    }
}
