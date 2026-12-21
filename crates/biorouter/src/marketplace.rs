use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use serde::Deserialize;
use url::Url;

use crate::catalog_search::{
    names_only_the_license, rank, CatalogSearch, Weight, EXTENSION_NOISE, SKILL_NOISE,
};
use crate::config::paths::Paths;
use crate::privacy::affiliation::InstitutionId;
use crate::privacy::{ExtensionAffiliation, ProviderTier};

pub const REGISTRY_URL: &str = "https://biorouter.ucsf.edu/registry.json";
const REGISTRY_SOURCE: &str = "https://biorouter.ucsf.edu/baam";
pub const MAX_REGISTRY_BYTES: usize = 2 * 1024 * 1024;
const MAX_ENTRIES: usize = 4_096;
const MAX_INSTITUTIONS: usize = 64;
const MAX_AFFILIATIONS: usize = 32;
const MAX_TEXT_BYTES: usize = 16 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const EMBEDDED_REGISTRY: &[u8] = include_bytes!("../../../landing/registry.json");
const ASSET_HOSTS: &[&str] = &[
    "biorouter.ucsf.edu",
    "github.com",
    "objects.githubusercontent.com",
    "raw.githubusercontent.com",
    "codeload.github.com",
];

#[derive(Debug, thiserror::Error)]
pub enum MarketplaceError {
    #[error("marketplace registry is invalid: {0}")]
    InvalidRegistry(String),
    #[error("marketplace registry is {actual} bytes; limit is {limit} bytes")]
    RegistryTooLarge { actual: usize, limit: usize },
    #[error("extension `{id}` is not in the trusted marketplace registry")]
    UnknownExtension { id: String },
    #[error("extension `{id}` is unavailable to this caller")]
    ExtensionUnavailableForCaller { id: String },
    #[error("skill `{id}` is not in the trusted marketplace registry")]
    UnknownSkill { id: String },
    /// The catalog floor declared for the row (`extensions.<id>.min_biorouter`
    /// in the declarations channel, `crate::marketplace_declarations`) is above
    /// this build. The words are the ones
    /// `extension_install::brxt::check_host_version` gives for the manifest's own
    /// floor after a download, so a person reads one refusal whichever check
    /// stops the install; this one stops it before anything is downloaded.
    #[error(
        "This extension requires Biorouter {floor} or later. You are running Biorouter {running}."
    )]
    RequiresNewerBiorouter {
        floor: semver::Version,
        running: semver::Version,
    },
    #[error("marketplace registry fetch failed: {0}")]
    Fetch(String),
    #[error("marketplace cache failed: {0}")]
    Cache(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarketplaceExtensionDescriptor {
    pub registry_id: String,
    pub extension_name: String,
    /// Whether the registry actually stated `extension_name`, as opposed to
    /// `extension_name` being the registry id by fallback. Only a stated name
    /// is advertised to the model.
    pub advertises_name: bool,
    pub name: String,
    pub organization: String,
    pub version: String,
    pub description: String,
    pub tags: Vec<String>,
    pub download_url: Url,
    pub filename: String,
    pub license: String,
    pub privacy: ProviderTier,
    pub affiliation: ExtensionAffiliation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarketplaceSkillDescriptor {
    pub registry_id: String,
    pub name: String,
    pub category: String,
    pub skill_type: String,
    pub description: String,
    pub tags: Vec<String>,
    pub keywords: Vec<String>,
    pub download_url: Url,
    pub filename: String,
    pub license: String,
}

#[derive(Clone, Debug)]
pub struct MarketplaceCatalog {
    extensions: BTreeMap<String, MarketplaceExtensionDescriptor>,
    skills: BTreeMap<String, MarketplaceSkillDescriptor>,
    /// Declarations a test pins to this catalog in place of the loaded ones.
    /// Outside tests every floor comes from the declarations channel's loaded
    /// document (`crate::marketplace_declarations::min_biorouter`).
    #[cfg(test)]
    declarations: Option<std::sync::Arc<crate::marketplace_declarations::Declarations>>,
}

impl MarketplaceCatalog {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MarketplaceError> {
        if bytes.len() > MAX_REGISTRY_BYTES {
            return Err(MarketplaceError::RegistryTooLarge {
                actual: bytes.len(),
                limit: MAX_REGISTRY_BYTES,
            });
        }
        let raw: RawRegistry = serde_json::from_slice(bytes)
            .map_err(|error| MarketplaceError::InvalidRegistry(error.to_string()))?;
        raw.validate()
    }

    pub fn browse_extensions(&self, caller: ProviderTier) -> Vec<&MarketplaceExtensionDescriptor> {
        self.extensions
            .values()
            .filter(|entry| caller.is_private() || entry.privacy == ProviderTier::Public)
            .collect()
    }

    /// Rank the extensions visible to `caller` against a free-text query. How a
    /// query is matched — and why a phrase is a union of its words rather than
    /// one substring (finding F5) — is documented in `catalog_search.rs`.
    ///
    /// The caller filter runs FIRST, so an extension hidden from `caller` is
    /// never scored and cannot move, or be counted among, what it is shown.
    pub fn search_extensions(
        &self,
        caller: ProviderTier,
        query: &str,
    ) -> CatalogSearch<'_, MarketplaceExtensionDescriptor> {
        rank(
            query,
            EXTENSION_NOISE,
            self.browse_extensions(caller),
            |entry| {
                let mut fields = vec![
                    (entry.registry_id.as_str(), Weight::Name),
                    (entry.extension_name.as_str(), Weight::Name),
                    (entry.name.as_str(), Weight::Name),
                    (entry.organization.as_str(), Weight::Label),
                    (entry.description.as_str(), Weight::Prose),
                ];
                fields.extend(
                    entry
                        .tags
                        .iter()
                        .filter(|tag| !names_only_the_license(tag, &entry.license))
                        .map(|tag| (tag.as_str(), Weight::Label)),
                );
                fields
            },
        )
    }

    pub fn browse_skills(&self) -> Vec<&MarketplaceSkillDescriptor> {
        self.skills.values().collect()
    }

    /// Rank every skill against a free-text query, matched as documented in
    /// `catalog_search.rs`.
    ///
    /// ⚠ **`category` is not among the fields, and that is the licence's argument
    /// one field further on.** A curation bucket names most of the catalog —
    /// measured over the shipped registry, `Core` is 57 of 129 skills and
    /// `Biomedical` 63 — so searching it turned a short query into the shelf:
    /// `core` → 59 of 129, `cor` → 59, `ore` → 61, `biomedical` → 65. None of
    /// those answers was about a topic the user named. Every surface that shows
    /// the category offers it as a CONTROL instead — `Filter` chips in the
    /// desktop Browse-skills modal (`BrowseSkillsModal.tsx`), three
    /// `data-facet="category"` chips on the website shelf — and the website's
    /// matcher never searched the field at all, so leaving it out is also what
    /// puts the three copies of this matcher in step. `skill_type` is absent for
    /// the same reason and always has been: it is the `data-type` facet.
    pub fn search_skills(&self, query: &str) -> CatalogSearch<'_, MarketplaceSkillDescriptor> {
        rank(query, SKILL_NOISE, self.skills.values(), |entry| {
            let mut fields = vec![
                (entry.registry_id.as_str(), Weight::Name),
                (entry.name.as_str(), Weight::Name),
                (entry.description.as_str(), Weight::Prose),
            ];
            fields.extend(
                entry
                    .tags
                    .iter()
                    .filter(|tag| !names_only_the_license(tag, &entry.license))
                    .map(|tag| (tag.as_str(), Weight::Label)),
            );
            fields.extend(
                entry
                    .keywords
                    .iter()
                    .filter(|keyword| !names_only_the_license(keyword, &entry.license))
                    .map(|keyword| (keyword.as_str(), Weight::Label)),
            );
            fields
        })
    }

    /// Resolve a row to install it: the caller may see it, and this build is at
    /// or above the row's catalog floor.
    ///
    /// The floor (OP-P0-07) is read from the declarations channel each time a
    /// row is resolved here, never carried in the descriptor: registry v2 is
    /// parsed strictly, so a floor in `registry.json` would make every released
    /// app reject the live registry. It is checked before any download, with
    /// the words the manifest check (`check_host_version`, which stays
    /// authoritative) gives once a bundle has been fetched. Because an install
    /// resolves its row again after the person approves it, a floor that
    /// appears between the card and the click still refuses the install.
    pub fn resolve_extension_for_install(
        &self,
        id: &str,
        caller: ProviderTier,
    ) -> Result<&MarketplaceExtensionDescriptor, MarketplaceError> {
        let entry = self.resolve_extension_entry(id, caller)?;
        validate_floor(self.extension_floor(&entry.registry_id))?;
        Ok(entry)
    }

    /// Resolve a row to remove what it installed. Removal never downloads, so a
    /// row whose catalog floor is above this build still names its extension:
    /// a person can uninstall what an older catalog let them install. The
    /// caller check is the install's, so a private row stays hidden from a
    /// public caller here too. Every door that removes resolves through this
    /// one, the agent's uninstall preflight (`preflight_marketplace_deletions`)
    /// included. An install's receipt reads its row's facts through this one
    /// too (`resolve_marketplace_row`), since that read refuses nothing.
    pub fn resolve_extension_for_removal(
        &self,
        id: &str,
        caller: ProviderTier,
    ) -> Result<&MarketplaceExtensionDescriptor, MarketplaceError> {
        self.resolve_extension_entry(id, caller)
    }

    /// The row an id names, through the rename map, if the caller may see it.
    fn resolve_extension_entry(
        &self,
        id: &str,
        caller: ProviderTier,
    ) -> Result<&MarketplaceExtensionDescriptor, MarketplaceError> {
        // Install authorization is absolute: the diagnostic privacy switch may
        // relax ordinary data-flow gates, but it cannot confer marketplace
        // authority on a public model.
        // A registry id the rename map retired (`cdwagent`, now `cdw`) still names its
        // extension: a chat, a skill or a person who typed the id from before the BAAM
        // switch reaches the same entry. The answer a caller gets for it is the new id's,
        // so a public caller is refused a private one exactly as before.
        let entry = self.extensions.get(id).or_else(|| {
            let key = id.split_whitespace().collect::<String>().to_lowercase();
            let rename = crate::config::extension_renames::rename_of(&key)?;
            self.extensions.get(rename.to.as_str())
        });
        let Some(entry) = entry else {
            return Err(if caller.is_private() {
                MarketplaceError::UnknownExtension { id: id.to_owned() }
            } else {
                // A public caller sees the complete public catalog. Collapse an
                // unknown id onto the same answer as a hidden private id so
                // exact-id preflight is not a private catalog membership oracle.
                MarketplaceError::ExtensionUnavailableForCaller { id: id.to_owned() }
            });
        };
        if !caller.is_private() && entry.privacy.is_private() {
            return Err(MarketplaceError::ExtensionUnavailableForCaller { id: id.to_owned() });
        }
        Ok(entry)
    }

    /// The catalog floor declared for a registry id
    /// (`extensions.<id>.min_biorouter` in the declarations channel), when one
    /// is declared.
    pub fn extension_floor(&self, id: &str) -> Option<semver::Version> {
        #[cfg(test)]
        if let Some(declarations) = &self.declarations {
            return declarations.min_biorouter(id).cloned();
        }
        crate::marketplace_declarations::min_biorouter(id)
    }

    /// Pin `declarations` to this catalog in place of the loaded ones, so a
    /// test reads a floor it chose rather than the process's loaded document.
    #[cfg(test)]
    pub(crate) fn with_declarations(
        mut self,
        declarations: crate::marketplace_declarations::Declarations,
    ) -> Self {
        self.declarations = Some(std::sync::Arc::new(declarations));
        self
    }

    pub(crate) fn matches_extension_receipt(&self, recorded: &str, registry_id: &str) -> bool {
        use crate::config::extension_renames::old_keys;
        use crate::privacy::provenance::registry_id_matches;

        // An exact row takes precedence over a rename or a legacy version suffix.
        if self.extensions.contains_key(recorded) {
            return recorded == registry_id;
        }
        registry_id_matches(recorded, registry_id)
            || old_keys(registry_id)
                .any(|old| !self.extensions.contains_key(old) && registry_id_matches(recorded, old))
    }

    pub fn resolve_skill_for_install(
        &self,
        id: &str,
    ) -> Result<&MarketplaceSkillDescriptor, MarketplaceError> {
        self.skills
            .get(id)
            .ok_or_else(|| MarketplaceError::UnknownSkill { id: id.to_owned() })
    }

    fn raise_daemon_privacy_authority(&self) -> Result<(), MarketplaceError> {
        crate::privacy::registry_live::raise_private_extensions(
            self.extensions
                .values()
                .filter(|entry| entry.privacy.is_private())
                .map(|entry| {
                    let affiliation = match &entry.affiliation {
                        ExtensionAffiliation::Any => None,
                        ExtensionAffiliation::Institutions(ids) => Some(
                            ids.iter()
                                .map(|id| id.as_str().to_owned())
                                .collect::<BTreeSet<_>>(),
                        ),
                    };
                    (
                        entry.registry_id.clone(),
                        entry.extension_name.clone(),
                        affiliation,
                    )
                }),
        )
        .map_err(MarketplaceError::Cache)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRegistry {
    version: u64,
    source: String,
    institutions: BTreeMap<String, String>,
    extensions: Vec<RawExtension>,
    skills: Vec<RawSkill>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExtension {
    id: String,
    name: String,
    organization: String,
    version: String,
    description: String,
    tags: Vec<String>,
    github: String,
    download: String,
    filename: String,
    license: String,
    privacy: ProviderTier,
    extension_name: Option<String>,
    affiliation: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSkill {
    id: String,
    name: String,
    category: String,
    #[serde(rename = "type")]
    skill_type: String,
    description: String,
    tags: Vec<String>,
    keywords: Vec<String>,
    download: String,
    filename: String,
    license: String,
}

impl RawRegistry {
    fn validate(self) -> Result<MarketplaceCatalog, MarketplaceError> {
        self.validate_metadata()?;
        let institutions = validate_institutions(&self.institutions)?;

        let mut extensions = BTreeMap::new();
        let mut extension_names = BTreeSet::new();
        for raw in self.extensions {
            let id = raw.id.clone();
            let entry = validate_extension(raw, &institutions, &mut extension_names)?;
            if extensions.insert(id.clone(), entry).is_some() {
                return invalid(format!("duplicate extension id `{id}`"));
            }
        }

        let mut skills = BTreeMap::new();
        for raw in self.skills {
            let id = raw.id.clone();
            let entry = validate_skill(raw)?;
            if skills.insert(id.clone(), entry).is_some() {
                return invalid(format!("duplicate skill id `{id}`"));
            }
        }

        Ok(MarketplaceCatalog {
            extensions,
            skills,
            #[cfg(test)]
            declarations: None,
        })
    }

    fn validate_metadata(&self) -> Result<(), MarketplaceError> {
        if self.version != 2 {
            return invalid(format!("unsupported version {}", self.version));
        }
        if self.source != REGISTRY_SOURCE {
            return invalid("unexpected registry source");
        }
        if self.institutions.len() > MAX_INSTITUTIONS {
            return invalid("too many institutions");
        }
        if self.extensions.len() + self.skills.len() > MAX_ENTRIES {
            return invalid("too many registry entries");
        }
        Ok(())
    }
}

/// Refuse an install whose catalog floor is above this build. The floor is
/// already a plain semver version: the declarations reader drops a row whose
/// `min_biorouter` is anything else (the shared case table,
/// `landing/scripts/lib/declarations-cases.json`).
fn validate_floor(floor: Option<semver::Version>) -> Result<(), MarketplaceError> {
    let Some(floor) = floor else {
        return Ok(());
    };
    let running = running_biorouter_version();
    if running.cmp_precedence(&floor).is_lt() {
        return Err(MarketplaceError::RequiresNewerBiorouter { floor, running });
    }
    Ok(())
}

/// This build's version, the one `check_host_version` compares a manifest with.
fn running_biorouter_version() -> semver::Version {
    semver::Version::parse(env!("CARGO_PKG_VERSION"))
        .expect("the workspace version is a semver version")
}

fn validate_institutions(
    institutions: &BTreeMap<String, String>,
) -> Result<BTreeSet<String>, MarketplaceError> {
    let mut validated = BTreeSet::new();
    for (id, display_name) in institutions {
        validate_id(id, "institution id")?;
        validate_text(display_name, "institution name")?;
        validated.insert(id.clone());
    }
    Ok(validated)
}

fn validate_extension(
    raw: RawExtension,
    institutions: &BTreeSet<String>,
    extension_names: &mut BTreeSet<String>,
) -> Result<MarketplaceExtensionDescriptor, MarketplaceError> {
    validate_id(&raw.id, "extension id")?;
    validate_text(&raw.name, "extension name")?;
    validate_text(&raw.organization, "extension organization")?;
    validate_text(&raw.version, "extension version")?;
    validate_text(&raw.description, "extension description")?;
    validate_text(&raw.license, "extension license")?;
    validate_text_list(&raw.tags, "extension tags")?;
    validate_https_url(&raw.github, None)?;
    if !raw.filename.ends_with(".brxt") {
        return invalid(format!(
            "extension `{}` asset must be a .brxt bundle",
            raw.id
        ));
    }
    let download_url = validate_https_url(&raw.download, Some(&raw.filename))?;
    // ⚠ **The fallback is a GUESS, and it was advertised as fact.** With no
    // `extension_name` the descriptor took the registry id — so SPOKEAgent, whose
    // id carried its version, was advertised to the model as
    // `extensionName: "spokeagent-0.4.1"` while the extension that actually
    // installs is `spokeagent` (the name comes from the downloaded bundle's
    // manifest). A model that passed the advertised name to `manage_extensions`
    // got "not found". The fallback survives because it is what the uniqueness
    // check and the known-authority raise key on, but `advertises_name` records
    // that it was inferred, and `marketplace_descriptor_json` omits the field
    // rather than stating a name nobody verified.
    let has_extension_name = raw.extension_name.is_some();
    let extension_name = raw.extension_name.unwrap_or_else(|| raw.id.clone());
    validate_id(&extension_name, "extension runtime name")?;
    if !extension_names.insert(extension_name.clone()) {
        return invalid(format!(
            "duplicate extension runtime name `{extension_name}`"
        ));
    }
    if raw.privacy == ProviderTier::Public && raw.affiliation.is_some() {
        return invalid(format!(
            "public extension `{}` cannot declare affiliation",
            raw.id
        ));
    }
    if raw.privacy == ProviderTier::Private && !has_extension_name {
        return invalid(format!(
            "private extension `{}` requires extension_name",
            raw.id
        ));
    }
    let affiliation = validate_affiliation(&raw.id, raw.affiliation, institutions)?;
    let (privacy, affiliation) =
        raise_with_known_authority(raw.privacy, affiliation, [&raw.id, &extension_name]);
    Ok(MarketplaceExtensionDescriptor {
        registry_id: raw.id,
        extension_name,
        advertises_name: has_extension_name,
        name: raw.name,
        organization: raw.organization,
        version: raw.version,
        description: raw.description,
        tags: raw.tags,
        download_url,
        filename: raw.filename,
        license: raw.license,
        privacy,
        affiliation,
    })
}

fn validate_affiliation(
    extension_id: &str,
    affiliation: Option<Vec<String>>,
    institutions: &BTreeSet<String>,
) -> Result<ExtensionAffiliation, MarketplaceError> {
    let Some(ids) = affiliation else {
        return Ok(ExtensionAffiliation::Any);
    };
    if ids.len() > MAX_AFFILIATIONS {
        return invalid(format!("too many affiliations for `{extension_id}`"));
    }
    let mut validated = BTreeSet::new();
    for id in ids {
        validate_id(&id, "affiliation")?;
        if !institutions.contains(&id) {
            return invalid(format!(
                "extension `{extension_id}` names unknown institution `{id}`"
            ));
        }
        validated.insert(InstitutionId::new(&id));
    }
    Ok(ExtensionAffiliation::Institutions(validated))
}

fn raise_with_known_authority(
    mut privacy: ProviderTier,
    mut affiliation: ExtensionAffiliation,
    identities: [&str; 2],
) -> (ProviderTier, ExtensionAffiliation) {
    for identity in identities {
        let known = crate::privacy::resolve_extension(identity, None);
        if known.tier.is_private() {
            privacy = ProviderTier::Private;
            affiliation = crate::privacy::affiliation::restrict_extension_affiliation(
                affiliation,
                known.affiliation,
            );
        }
    }
    (privacy, affiliation)
}

fn validate_skill(raw: RawSkill) -> Result<MarketplaceSkillDescriptor, MarketplaceError> {
    validate_id(&raw.id, "skill id")?;
    validate_text(&raw.name, "skill name")?;
    validate_text(&raw.category, "skill category")?;
    validate_text(&raw.skill_type, "skill type")?;
    validate_text(&raw.description, "skill description")?;
    validate_text(&raw.license, "skill license")?;
    validate_text_list(&raw.tags, "skill tags")?;
    validate_text_list(&raw.keywords, "skill keywords")?;
    if !raw.filename.ends_with(".zip") {
        return invalid(format!("skill `{}` asset must be a .zip archive", raw.id));
    }
    let download_url = validate_https_url(&raw.download, Some(&raw.filename))?;
    Ok(MarketplaceSkillDescriptor {
        registry_id: raw.id,
        name: raw.name,
        category: raw.category,
        skill_type: raw.skill_type,
        description: raw.description,
        tags: raw.tags,
        keywords: raw.keywords,
        download_url,
        filename: raw.filename,
        license: raw.license,
    })
}

/// The catalog id rule. It has one definition, in the declarations parser
/// (`biorouter_mcp::secret_guard::declared::is_catalog_id`), so the registry,
/// the credits and the declarations channel judge every id alike, and the
/// BAAM build check holds the same rule through the shared case table.
pub(crate) fn validate_id(value: &str, field: &str) -> Result<(), MarketplaceError> {
    if !biorouter_mcp::secret_guard::declared::is_catalog_id(value) {
        return invalid(format!("invalid {field} `{value}`"));
    }
    Ok(())
}

fn validate_text(value: &str, field: &str) -> Result<(), MarketplaceError> {
    if value.trim().is_empty()
        || value.len() > MAX_TEXT_BYTES
        || value.chars().any(char::is_control)
    {
        return invalid(format!("invalid {field}"));
    }
    Ok(())
}

fn validate_text_list(values: &[String], field: &str) -> Result<(), MarketplaceError> {
    if values.len() > 256 {
        return invalid(format!("too many {field}"));
    }
    for value in values {
        validate_text(value, field)?;
    }
    Ok(())
}

fn validate_https_url(value: &str, filename: Option<&str>) -> Result<Url, MarketplaceError> {
    let url = Url::parse(value).map_err(|error| {
        MarketplaceError::InvalidRegistry(format!("invalid asset URL: {error}"))
    })?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !ASSET_HOSTS.contains(&host)
    {
        return invalid(format!("untrusted asset URL `{value}`"));
    }
    if let Some(filename) = filename {
        validate_id_filename(filename)?;
        if url.path_segments().and_then(Iterator::last) != Some(filename) {
            return invalid(format!("asset URL does not end in `{filename}`"));
        }
    }
    Ok(url)
}

fn validate_id_filename(filename: &str) -> Result<(), MarketplaceError> {
    if filename.is_empty()
        || filename.len() > 255
        || filename.contains('/')
        || filename.contains('\\')
        || filename.chars().any(char::is_control)
        || !filename
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        || !(filename.ends_with(".brxt") || filename.ends_with(".zip"))
    {
        return invalid(format!("invalid asset filename `{filename}`"));
    }
    Ok(())
}

fn invalid<T>(message: impl Into<String>) -> Result<T, MarketplaceError> {
    Err(MarketplaceError::InvalidRegistry(message.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarketplaceCatalogSource {
    Live,
    LastGood,
    Embedded,
}

#[derive(Debug)]
pub struct MarketplaceCatalogLoad {
    pub catalog: MarketplaceCatalog,
    pub source: MarketplaceCatalogSource,
    pub cache_warning: Option<String>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct DirectInstallPin {
    pub(crate) sha256: String,
    pub(crate) name: String,
}

impl MarketplaceCatalogLoad {
    pub fn is_stale(&self) -> bool {
        self.source != MarketplaceCatalogSource::Live
    }

    pub(crate) fn direct_install_pin(
        &self,
        entry: &MarketplaceExtensionDescriptor,
    ) -> Option<&'static DirectInstallPin> {
        use std::sync::LazyLock;

        static BUNDLED: LazyLock<Option<MarketplaceCatalog>> =
            LazyLock::new(|| MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY).ok());
        static PINS: LazyLock<Option<BTreeMap<String, DirectInstallPin>>> = LazyLock::new(|| {
            serde_json::from_str(include_str!(
                "../../../landing/catalog/baam-archive-digests.json"
            ))
            .ok()
        });

        if self.is_stale()
            || entry.privacy != ProviderTier::Public
            || self.catalog.extensions.get(&entry.registry_id)? != entry
            || BUNDLED.as_ref()?.extensions.get(&entry.registry_id)? != entry
        {
            return None;
        }
        let pin = PINS.as_ref()?.get(entry.download_url.as_str())?;
        (pin.sha256.len() == 64
            && pin
                .sha256
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            && !pin.name.trim().is_empty()
            && (!entry.advertises_name
                || crate::extension_rename::is_same_extension(&pin.name, &entry.extension_name)))
        .then_some(pin)
    }

    /// The registry snapshot shipped in the binary, loaded as the tools see it
    /// offline — for tests of what a tool builds from a catalog, which must not
    /// depend on the network.
    #[cfg(test)]
    pub(crate) fn embedded_for_test() -> Self {
        Self {
            catalog: MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY)
                .expect("the shipped registry is a valid catalog"),
            source: MarketplaceCatalogSource::Embedded,
            cache_warning: None,
        }
    }
}

/// The registry, and beside it the declarations channel
/// (`crate::marketplace_declarations`), fetched at once: a caller that reads the
/// catalog to install from it then sees the floors published with it.
pub async fn load_marketplace_catalog() -> Result<MarketplaceCatalogLoad, MarketplaceError> {
    let fetcher = ReqwestRegistryFetcher::new(REGISTRY_URL, MAX_REGISTRY_BYTES)?;
    // Bound to a local: `join!` keeps the futures past the statement that
    // builds them, so a temporary path would not live long enough.
    let cache = Paths::in_state_dir("marketplace/registry-last-good.json");
    let (catalog, _declarations) = tokio::join!(
        load_marketplace_catalog_from(&fetcher, &cache),
        crate::marketplace_declarations::refresh(),
    );
    catalog
}

/// The registry through `fetcher`, with its last good copy at `cache_path`,
/// loaded by the same rule as [`load_marketplace_catalog`] (live, then last
/// good, then embedded) and raising the private authority the same way. The
/// install transaction reads its row through this, so a test can hand it a
/// registry without the network.
pub(crate) async fn load_marketplace_catalog_from(
    fetcher: &dyn RegistryFetcher,
    cache_path: &Path,
) -> Result<MarketplaceCatalogLoad, MarketplaceError> {
    load_with(fetcher, cache_path, EMBEDDED_REGISTRY, true).await
}

/// Fetches one published document. The registry and its sibling `credits.json`
/// (`crate::marketplace_credits`) share it, so both are fetched under the same
/// rules: one timeout, no redirects, a byte limit checked before and while the
/// body streams.
#[async_trait]
pub(crate) trait RegistryFetcher: Sync {
    async fn fetch(&self) -> Result<Vec<u8>, MarketplaceError>;
}

pub(crate) struct ReqwestRegistryFetcher {
    client: reqwest::Client,
    url: &'static str,
    limit: usize,
}

impl ReqwestRegistryFetcher {
    /// A fetcher for one fixed `url`, refusing a body over `limit` bytes.
    pub(crate) fn new(url: &'static str, limit: usize) -> Result<Self, MarketplaceError> {
        let client = reqwest::Client::builder()
            .timeout(FETCH_TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| MarketplaceError::Fetch(error.to_string()))?;
        Ok(Self { client, url, limit })
    }
}

#[async_trait]
impl RegistryFetcher for ReqwestRegistryFetcher {
    async fn fetch(&self) -> Result<Vec<u8>, MarketplaceError> {
        let limit = self.limit;
        let response = self
            .client
            .get(self.url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(
                reqwest::header::USER_AGENT,
                concat!("Biorouter/", env!("CARGO_PKG_VERSION")),
            )
            .send()
            .await
            .map_err(|error| MarketplaceError::Fetch(error.to_string()))?
            .error_for_status()
            .map_err(|error| MarketplaceError::Fetch(error.to_string()))?;
        if response
            .content_length()
            .is_some_and(|size| size > u64::try_from(limit).unwrap_or(u64::MAX))
        {
            return Err(MarketplaceError::RegistryTooLarge {
                actual: usize::try_from(response.content_length().unwrap_or(u64::MAX))
                    .unwrap_or(usize::MAX),
                limit,
            });
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| MarketplaceError::Fetch(error.to_string()))?;
            let actual = bytes.len().saturating_add(chunk.len());
            if actual > limit {
                return Err(MarketplaceError::RegistryTooLarge { actual, limit });
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

async fn load_with(
    fetcher: &dyn RegistryFetcher,
    cache_path: &Path,
    embedded: &[u8],
    publish_authority: bool,
) -> Result<MarketplaceCatalogLoad, MarketplaceError> {
    let embedded_catalog = MarketplaceCatalog::from_bytes(embedded)?;
    if let Ok(bytes) = fetcher.fetch().await {
        if let Ok(catalog) = MarketplaceCatalog::from_bytes(&bytes) {
            let cache_warning = atomic_write(cache_path, &bytes)
                .err()
                .map(|error| error.to_string());
            if publish_authority {
                catalog.raise_daemon_privacy_authority()?;
            }
            return Ok(MarketplaceCatalogLoad {
                catalog,
                source: MarketplaceCatalogSource::Live,
                cache_warning,
            });
        }
    }
    if let Ok(bytes) = std::fs::read(cache_path) {
        if let Ok(catalog) = MarketplaceCatalog::from_bytes(&bytes) {
            if publish_authority {
                catalog.raise_daemon_privacy_authority()?;
            }
            return Ok(MarketplaceCatalogLoad {
                catalog,
                source: MarketplaceCatalogSource::LastGood,
                cache_warning: None,
            });
        }
    }
    if publish_authority {
        embedded_catalog.raise_daemon_privacy_authority()?;
    }
    Ok(MarketplaceCatalogLoad {
        catalog: embedded_catalog,
        source: MarketplaceCatalogSource::Embedded,
        cache_warning: None,
    })
}

/// A fetcher for a process with no HTTP client at all: every fetch fails, so a
/// sibling document still loads from its last good copy or the embedded one.
pub(crate) struct UnreachableFetcher;

#[async_trait]
impl RegistryFetcher for UnreachableFetcher {
    async fn fetch(&self) -> Result<Vec<u8>, MarketplaceError> {
        Err(MarketplaceError::Fetch("no HTTP client".to_owned()))
    }
}

/// One document published beside the registry (`credits.json`,
/// `declarations.json`), loaded by one rule: the live copy when it parses, else
/// the last good copy on disk, else the copy this release embeds. The live
/// bytes become the last good copy only after they parsed, written atomically,
/// so a broken or newer-format document never replaces a good one. The last
/// good copy is read with a bound of `cache_limit` bytes.
pub(crate) async fn load_sibling_document<T, E>(
    fetcher: &dyn RegistryFetcher,
    cache_path: &Path,
    cache_limit: usize,
    embedded: &[u8],
    parse: impl Fn(&[u8]) -> Result<T, E>,
) -> Result<(T, MarketplaceCatalogSource), E> {
    if let Ok(bytes) = fetcher.fetch().await {
        if let Ok(value) = parse(&bytes) {
            if let Err(error) = atomic_write(cache_path, &bytes) {
                tracing::warn!(
                    "could not keep the last good copy at {}: {error}",
                    cache_path.display()
                );
            }
            return Ok((value, MarketplaceCatalogSource::Live));
        }
    }
    if let Some(value) = read_last_good(cache_path, cache_limit, &parse) {
        return Ok((value, MarketplaceCatalogSource::LastGood));
    }
    parse(embedded).map(|value| (value, MarketplaceCatalogSource::Embedded))
}

/// The last good copy of a sibling document, read synchronously with a bound,
/// when it exists and parses.
pub(crate) fn read_last_good<T, E>(
    cache_path: &Path,
    cache_limit: usize,
    parse: impl Fn(&[u8]) -> Result<T, E>,
) -> Option<T> {
    let bytes = biorouter_mcp::secret_guard::declared::read_bounded(cache_path, cache_limit)?;
    parse(&bytes).ok()
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), MarketplaceError> {
    let parent = path
        .parent()
        .ok_or_else(|| MarketplaceError::Cache("cache path has no parent".to_owned()))?;
    std::fs::create_dir_all(parent).map_err(|error| MarketplaceError::Cache(error.to_string()))?;
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| MarketplaceError::Cache(error.to_string()))?;
    file.write_all(bytes)
        .and_then(|()| file.as_file_mut().sync_all())
        .map_err(|error| MarketplaceError::Cache(error.to_string()))?;
    file.persist(path)
        .map_err(|error| MarketplaceError::Cache(error.error.to_string()))?;
    Ok(())
}

#[cfg(test)]
pub(crate) struct FakeFetcher {
    result: Result<Vec<u8>, String>,
}

#[cfg(test)]
impl FakeFetcher {
    pub(crate) fn bytes(bytes: Vec<u8>) -> Self {
        Self { result: Ok(bytes) }
    }

    pub(crate) fn offline() -> Self {
        Self {
            result: Err("offline".to_owned()),
        }
    }
}

#[cfg(test)]
#[async_trait]
impl RegistryFetcher for FakeFetcher {
    async fn fetch(&self) -> Result<Vec<u8>, MarketplaceError> {
        self.result.clone().map_err(MarketplaceError::Fetch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy::ProviderTier;
    use serde_json::json;

    #[test]
    fn direct_install_requires_an_exact_bundled_public_row_and_live_source() {
        let mut loaded = MarketplaceCatalogLoad::embedded_for_test();
        loaded.source = MarketplaceCatalogSource::Live;
        let entry = loaded
            .catalog
            .extensions
            .values()
            .find(|entry| !entry.advertises_name && loaded.direct_install_pin(entry).is_some())
            .expect("a bundled release without a registry name has a manifest pin")
            .clone();
        let pin = loaded.direct_install_pin(&entry).unwrap();
        assert!(!pin.name.is_empty());

        loaded.source = MarketplaceCatalogSource::Embedded;
        assert_eq!(loaded.direct_install_pin(&entry), None);
        loaded.source = MarketplaceCatalogSource::Live;

        let private = loaded
            .catalog
            .extensions
            .values()
            .find(|entry| entry.privacy.is_private())
            .expect("the bundled registry has a private row");
        assert_eq!(loaded.direct_install_pin(private), None);
        let unpinned = loaded
            .catalog
            .extensions
            .values()
            .find(|entry| {
                entry.privacy == ProviderTier::Public && loaded.direct_install_pin(entry).is_none()
            })
            .expect("the bundled registry has a public row without an eligible pin");
        assert_eq!(loaded.direct_install_pin(unpinned), None);

        let row = loaded
            .catalog
            .extensions
            .get_mut(&entry.registry_id)
            .unwrap();
        row.description.push_str(" Changed.");
        assert_eq!(
            loaded.direct_install_pin(&loaded.catalog.extensions[&entry.registry_id]),
            None
        );
    }

    fn registry(extension_privacy: &str) -> Vec<u8> {
        serde_json::to_vec_pretty(&json!({
            "version": 2,
            "source": "https://biorouter.ucsf.edu/baam",
            "institutions": { "ucsf": "UCSF" },
            "extensions": [
                {
                    "id": "public-agent",
                    "name": "Public Agent",
                    "organization": "Example",
                    "version": "v1.2.3",
                    "description": "A public fixture",
                    "tags": ["fixture"],
                    "github": "https://github.com/example/public-agent",
                    "download": "https://github.com/example/public-agent/releases/download/v1.2.3/public-agent.brxt",
                    "filename": "public-agent.brxt",
                    "license": "Apache-2.0",
                    "privacy": extension_privacy
                },
                {
                    "id": "private-agent",
                    "name": "Private Agent",
                    "organization": "Example",
                    "version": "v2.0.0",
                    "description": "A private fixture",
                    "tags": ["fixture"],
                    "github": "https://github.com/example/private-agent",
                    "download": "https://github.com/example/private-agent/releases/download/v2.0.0/private-agent.brxt",
                    "filename": "private-agent.brxt",
                    "license": "Apache-2.0",
                    "privacy": "private",
                    "extension_name": "private-agent",
                    "affiliation": ["ucsf"]
                }
            ],
            "skills": [{
                "id": "fixture-skill",
                "name": "Fixture Skill",
                "category": "Testing",
                "type": "User-invocable",
                "description": "A skill fixture",
                "tags": ["fixture"],
                "keywords": ["fixture", "test"],
                "download": "https://github.com/example/skills/releases/download/fixture-skill/fixture-skill.zip",
                "filename": "fixture-skill.zip",
                "license": "Apache-2.0"
            }]
        }))
        .unwrap()
    }

    /// The fixture registry with one more public row, `example-notes`.
    fn registry_with_example_notes() -> Vec<u8> {
        let mut value: serde_json::Value = serde_json::from_slice(&registry("public")).unwrap();
        let mut row = value["extensions"][0].clone();
        row["id"] = json!("example-notes");
        row["name"] = json!("Example Notes");
        row["description"] = json!("An invented fixture");
        row["github"] = json!("https://github.com/example/example-notes");
        row["download"] = json!(
            "https://github.com/example/example-notes/releases/download/v1.2.3/example-notes.brxt"
        );
        row["filename"] = json!("example-notes.brxt");
        value["extensions"].as_array_mut().unwrap().push(row);
        serde_json::to_vec(&value).unwrap()
    }

    /// A declarations document that gives `id` the catalog floor `floor`.
    fn declarations_document(id: &str, floor: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "format": 1,
            "extensions": { id: { "min_biorouter": floor } },
            "tool_kinds": [],
            "credentials": []
        }))
        .unwrap()
    }

    /// Declarations that give `id` the floor `floor`, read by the declarations
    /// channel's own parser.
    fn declarations_with_floor(
        id: &str,
        floor: &str,
    ) -> crate::marketplace_declarations::Declarations {
        let declarations = crate::marketplace_declarations::Declarations::from_bytes(
            &declarations_document(id, floor),
        )
        .unwrap();
        assert_eq!(
            declarations
                .min_biorouter(id)
                .map(ToString::to_string)
                .as_deref(),
            Some(floor),
            "the fixture's floor must pass the declarations parser"
        );
        declarations
    }

    /// The fixture catalog with `floor` declared for its public row.
    fn catalog_with_floor(floor: &str) -> MarketplaceCatalog {
        MarketplaceCatalog::from_bytes(&registry("public"))
            .unwrap()
            .with_declarations(declarations_with_floor("public-agent", floor))
    }

    /// The sentence `check_host_version` gives once a bundle whose manifest
    /// declares `floor` has been downloaded.
    fn manifest_refusal(floor: &str) -> String {
        crate::extension_install::brxt::check_host_version(
            format!(r#"{{"minimum_biorouter_version":"{floor}"}}"#).as_bytes(),
        )
        .unwrap_err()
        .to_string()
    }

    /// OP-P0-07: the floor travels in the declarations channel, not in the
    /// registry. A floor published live for a row refuses its install before
    /// anything is downloaded, word for word as the manifest check would after
    /// a download, so a person reads one refusal whichever check stops them.
    #[tokio::test]
    async fn a_floor_declared_live_refuses_before_download() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("declarations-last-good.json");
        let (declarations, source) = load_sibling_document(
            &FakeFetcher::bytes(declarations_document("example-notes", "99.0.0")),
            &cache,
            crate::marketplace_declarations::MAX_DECLARATIONS_BYTES,
            crate::marketplace_declarations::EMBEDDED_DECLARATIONS,
            crate::marketplace_declarations::Declarations::from_bytes,
        )
        .await
        .unwrap();
        assert_eq!(source, MarketplaceCatalogSource::Live);

        let catalog = MarketplaceCatalog::from_bytes(&registry_with_example_notes())
            .unwrap()
            .with_declarations(declarations);
        for caller in [ProviderTier::Public, ProviderTier::Private] {
            let refusal = catalog
                .resolve_extension_for_install("example-notes", caller)
                .unwrap_err();
            assert!(
                matches!(refusal, MarketplaceError::RequiresNewerBiorouter { .. }),
                "{refusal}"
            );
            assert_eq!(refusal.to_string(), manifest_refusal("99.0.0"));
            // Removal downloads nothing, so the floor does not hold it.
            assert_eq!(
                catalog
                    .resolve_extension_for_removal("example-notes", caller)
                    .unwrap()
                    .registry_id,
                "example-notes"
            );
        }
        // A floor on one row leaves the others alone.
        assert!(catalog
            .resolve_extension_for_install("public-agent", ProviderTier::Public)
            .is_ok());
    }

    /// Registry v2 is parsed strictly, so a key added to a row would make every
    /// released app reject the live registry. A row never carries a floor; the
    /// declarations channel does.
    #[test]
    fn a_registry_row_never_carries_a_floor() {
        let mut value: serde_json::Value = serde_json::from_slice(&registry("public")).unwrap();
        value["extensions"][0]["min_biorouter"] = json!("0.1.0");
        let refusal = MarketplaceCatalog::from_bytes(&serde_json::to_vec(&value).unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            refusal.contains("unknown field `min_biorouter`"),
            "{refusal}"
        );
    }

    #[test]
    fn a_floor_at_or_below_the_running_version_resolves() {
        for floor in ["0.1.0", env!("CARGO_PKG_VERSION")] {
            assert!(
                catalog_with_floor(floor)
                    .resolve_extension_for_install("public-agent", ProviderTier::Public)
                    .is_ok(),
                "{floor}"
            );
        }
    }

    #[test]
    fn removal_still_names_a_row_above_its_floor() {
        let catalog = catalog_with_floor("99.0.0");
        let entry = catalog
            .resolve_extension_for_removal("public-agent", ProviderTier::Public)
            .unwrap();
        assert_eq!(entry.registry_id, "public-agent");
        assert_eq!(
            catalog
                .extension_floor("public-agent")
                .map(|floor| floor.to_string()),
            Some("99.0.0".to_owned())
        );
        assert_eq!(catalog.extension_floor("private-agent"), None);
        // A private row stays hidden from a public caller on removal too.
        assert!(matches!(
            catalog.resolve_extension_for_removal("private-agent", ProviderTier::Public),
            Err(MarketplaceError::ExtensionUnavailableForCaller { .. })
        ));
        assert!(catalog
            .resolve_extension_for_removal("private-agent", ProviderTier::Private)
            .is_ok());
    }

    /// Outside tests no catalog pins declarations, so every floor a catalog
    /// applies is the declarations channel's loaded document: live, else last
    /// good, else the copy this release embeds.
    #[test]
    fn an_unpinned_catalog_reads_the_loaded_declarations() {
        let catalog = MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY).unwrap();
        for id in catalog.extensions.keys() {
            assert_eq!(
                catalog.extension_floor(id),
                crate::marketplace_declarations::min_biorouter(id),
                "{id}"
            );
        }
        // A pinned document stands for the loaded one, and only in a test.
        let pinned = MarketplaceCatalog::from_bytes(&registry_with_example_notes())
            .unwrap()
            .with_declarations(declarations_with_floor("example-notes", "99.0.0"));
        assert_eq!(
            pinned
                .extension_floor("example-notes")
                .map(|floor| floor.to_string()),
            Some("99.0.0".to_owned())
        );
    }

    #[test]
    fn exact_id_resolution_binds_registry_owned_install_fields() {
        let catalog = MarketplaceCatalog::from_bytes(&registry("public")).unwrap();
        let trusted = catalog
            .resolve_extension_for_install("public-agent", ProviderTier::Public)
            .unwrap();
        assert_eq!(trusted.registry_id, "public-agent");
        assert_eq!(trusted.version, "v1.2.3");
        assert_eq!(trusted.download_url.host_str(), Some("github.com"));
        assert!(catalog
            .resolve_extension_for_install("PUBLIC-AGENT", ProviderTier::Private)
            .is_err());

        let skill = catalog.resolve_skill_for_install("fixture-skill").unwrap();
        assert_eq!(skill.registry_id, "fixture-skill");
        assert!(skill.download_url.path().ends_with("fixture-skill.zip"));
    }

    #[test]
    fn retired_receipts_match_the_current_row_unless_the_catalog_lists_them_separately() {
        let mut catalog = MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY).unwrap();
        assert!(catalog.matches_extension_receipt("spokeagent", "spoke"));
        assert!(catalog.matches_extension_receipt("spokeagent-0.4.1", "spoke"));
        assert!(!catalog.matches_extension_receipt("spokeagent-nightly", "spoke"));

        let mut old = catalog.extensions["spoke"].clone();
        old.registry_id = "spokeagent".to_owned();
        old.privacy = ProviderTier::Private;
        catalog.extensions.insert(old.registry_id.clone(), old);

        assert!(catalog
            .resolve_extension_for_install("spokeagent", ProviderTier::Public)
            .is_err());
        assert!(!catalog.matches_extension_receipt("spokeagent", "spoke"));
        assert!(!catalog.matches_extension_receipt("spokeagent-0.4.1", "spoke"));
        assert!(catalog.matches_extension_receipt("spokeagent-0.4.1", "spokeagent"));
    }

    #[test]
    fn shipped_registry_snapshot_is_a_valid_offline_catalog() {
        let catalog = MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY).unwrap();
        let spoke = catalog
            .resolve_extension_for_install("spoke", ProviderTier::Public)
            .unwrap();
        // The id before the BAAM switch reaches the same entry.
        assert_eq!(
            catalog
                .resolve_extension_for_install("spokeagent", ProviderTier::Public)
                .unwrap()
                .registry_id,
            "spoke"
        );
        // A private extension stays private under its old id: a public caller gets the
        // answer it gets for any hidden id.
        assert!(matches!(
            catalog.resolve_extension_for_install("cdwagent", ProviderTier::Public),
            Err(MarketplaceError::ExtensionUnavailableForCaller { .. })
        ));
        assert_eq!(
            catalog
                .resolve_extension_for_install("cdwagent", ProviderTier::Private)
                .unwrap()
                .registry_id,
            "cdw"
        );
        // ⚠ The ID carries no version. A registry id is a name, and SPOKEAgent's
        // used to be `spokeagent-0.4.1` — which the descriptor then advertised
        // as the extension's name, while the extension that installs is
        // `spokeagent`. Through v0.4.1 the card downloaded the versioned asset
        // `spokeagent-0.4.1.brxt`; from v0.5.0 it downloads the release's
        // unversioned `spokeagent.brxt`. Since the BAAM switch after 1.94.7 the id is
        // `spoke`, still downloading the legacy-named bundle until a named one ships.
        assert_eq!(spoke.version, "v0.5.5");
        assert_eq!(spoke.filename, "spokeagent.brxt");
        assert_eq!(spoke.extension_name, "spoke");
        assert!(
            spoke.advertises_name,
            "the registry must STATE the name, not leave it to the id fallback"
        );
        assert!(!catalog.browse_skills().is_empty());
    }

    /// No shipped registry id may carry a version. An id is a stable name; a
    /// version belongs in `version` and in the asset filename.
    #[test]
    fn no_shipped_registry_id_carries_a_version() {
        let catalog = MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY).unwrap();
        for entry in catalog.browse_extensions(ProviderTier::Private) {
            let bare = entry.version.trim_start_matches('v');
            assert!(
                !entry.registry_id.ends_with(bare) || bare.is_empty(),
                "registry id `{}` carries its version `{}`",
                entry.registry_id,
                entry.version
            );
        }
    }

    #[test]
    fn public_callers_never_browse_or_preflight_private_extensions() {
        let catalog = MarketplaceCatalog::from_bytes(&registry("public")).unwrap();
        assert_eq!(
            catalog
                .search_extensions(ProviderTier::Public, "agent")
                .len(),
            1
        );
        assert_eq!(
            catalog
                .search_extensions(ProviderTier::Private, "agent")
                .len(),
            2
        );
        assert!(matches!(
            catalog.resolve_extension_for_install("private-agent", ProviderTier::Public),
            Err(MarketplaceError::ExtensionUnavailableForCaller { .. })
        ));
        assert!(catalog
            .resolve_extension_for_install("private-agent", ProviderTier::Private)
            .is_ok());

        let hidden = catalog
            .resolve_extension_for_install("private-agent", ProviderTier::Public)
            .unwrap_err()
            .to_string();
        let absent = catalog
            .resolve_extension_for_install("not-in-the-registry", ProviderTier::Public)
            .unwrap_err()
            .to_string();
        assert_eq!(
            hidden.replace("private-agent", "<id>"),
            absent.replace("not-in-the-registry", "<id>"),
            "exact-id preflight must not reveal private catalog membership"
        );
    }

    /// Seven skill rows copied VERBATIM from `landing/registry.json` at
    /// 7c96d796, the registry the 2026-09-10 composer QA run measured finding
    /// F5 against. Frozen here rather than read from [`EMBEDDED_REGISTRY`] so
    /// the exact rankings below cannot drift when the registry gains a skill;
    /// the shipped-registry test after them pins only the measured shape.
    fn skills_snapshot() -> Vec<u8> {
        fn row(
            id: &str,
            name: &str,
            category: &str,
            kind: &str,
            description: &str,
            tags: &[&str],
            keywords: &[&str],
        ) -> serde_json::Value {
            json!({
                "id": id,
                "name": name,
                "category": category,
                "type": kind,
                "description": description,
                "tags": tags,
                "keywords": keywords,
                "download": format!("https://github.com/BaranziniLab/biorouter-skills/releases/download/skill-{id}/{id}.zip"),
                "filename": format!("{id}.zip"),
                "license": "Apache-2.0"
            })
        }
        serde_json::to_vec(&json!({
            "version": 2,
            "source": "https://biorouter.ucsf.edu/baam",
            "institutions": { "ucsf": "UCSF" },
            "extensions": [],
            "skills": [
                row("data-visualization", "Data Visualization", "Biomedical", "13 skills · auto-applied",
                    "Publication-quality plots: heatmaps, volcano, Manhattan, dimplots.",
                    &["ggplot2", "matplotlib", "ComplexHeatmap"],
                    &["data-visualization", "ggplot2", "matplotlib", "complexheatmap"]),
                row("ggplot-visualization", "ggplot2 Visualization", "Core", "Auto-applied · R plotting",
                    "Applies ggplot2 best-practice style when writing R plotting code.",
                    &["R", "ggplot2"], &[]),
                row("python-scripting", "Python Scripting", "Core", "Auto-applied · Python code",
                    "Applies Python naming, typing, error handling, and project structure conventions when writing Python code.",
                    &["Python"], &[]),
                row("r-scripting", "R Scripting", "Core", "Auto-applied · R code",
                    "Applies tidyverse conventions and documentation standards when writing or reviewing R code.",
                    &["R", "Tidyverse"], &[]),
                row("scientific-visual-communication", "Scientific Visual Communication", "Core",
                    "User-invocable · /scientific-visual-communication",
                    "Plans schematics, posters, slides, figure panels, infographics, visual abstracts, and source-to-visual traceability.",
                    &["Visuals", "Posters", "Apache-2.0"],
                    &["scientific-visual-communication", "schematics", "infographics", "posters", "slides", "visual", "abstracts", "apache"]),
                row("clinical-biostatistics", "Clinical Biostatistics", "Biomedical", "6 skills · auto-applied",
                    "Survival, mixed models, and clinical-trial statistical analysis.",
                    &["survival", "R", "lme4"], &["clinical-biostatistics", "survival", "r", "lme4"]),
                row("single-cell", "Single-cell", "Biomedical", "14 skills · auto-applied",
                    "scRNA-seq clustering, annotation, trajectory, and integration.",
                    &["Scanpy", "Seurat", "scVI"], &["single-cell", "scanpy", "seurat", "scvi"]),
            ]
        }))
        .unwrap()
    }

    fn skill_ids(search: &CatalogSearch<'_, MarketplaceSkillDescriptor>) -> Vec<String> {
        search
            .hits
            .iter()
            .map(|hit| hit.entry.registry_id.clone())
            .collect()
    }

    /// Finding F5, the three queries the QA run measured. The unfixed matcher
    /// asked whether the whole query was a substring of one field, so the
    /// phrase returned `total: 0` while each of its words, asked alone, found
    /// the skills it names. It now returns their union, ranked: the skill
    /// matching three of the four terms, then the two matching two, then the
    /// single-term matches.
    #[test]
    fn a_natural_language_skill_query_returns_the_union_ranked() {
        let catalog = MarketplaceCatalog::from_bytes(&skills_snapshot()).unwrap();

        let phrase = catalog.search_skills("R scripting ggplot visualization");
        assert_eq!(phrase.terms, ["r", "scripting", "ggplot", "visualization"]);
        assert_eq!(
            skill_ids(&phrase),
            [
                "ggplot-visualization",
                "r-scripting",
                "data-visualization",
                "python-scripting",
                "clinical-biostatistics",
            ],
            "measured before this fix: no hits at all"
        );
        assert_eq!(
            phrase.hits[0].matched_terms,
            ["r", "ggplot", "visualization"]
        );
        assert!(
            !skill_ids(&phrase).contains(&"scientific-visual-communication".to_owned()),
            "`visual` is not `visualization`: a long term must be found in the entry, not the \
             other way round"
        );

        // The two single-term controls, measured in the same chat as 2 and 1.
        assert_eq!(
            skill_ids(&catalog.search_skills("ggplot")),
            ["ggplot-visualization", "data-visualization"]
        );
        let id = catalog.search_skills("r-scripting");
        assert_eq!(
            skill_ids(&id)[0],
            "r-scripting",
            "the skill the query names ranks first, ahead of the other skills about R or \
             scripting"
        );
        assert_eq!(id.hits[0].matched_terms, ["r", "scripting"]);

        // The empty query stays the browse case, 129 of 129 in the QA run.
        assert_eq!(
            catalog.search_skills("").len(),
            catalog.browse_skills().len()
        );
    }

    /// The same property against the registry that ships in the binary — the
    /// offline fallback, and the snapshot of the live registry the QA run read.
    /// Only the measured SHAPE is pinned, so a new skill cannot fail it: the
    /// phrase finds every skill that each of its words finds alone.
    #[test]
    fn on_the_shipped_registry_a_phrase_finds_what_each_of_its_words_finds() {
        let catalog = MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY).unwrap();
        let phrase = skill_ids(&catalog.search_skills("R scripting ggplot visualization"));
        for word in ["ggplot", "r-scripting", "scripting", "visualization"] {
            for id in skill_ids(&catalog.search_skills(word)) {
                assert!(
                    phrase.contains(&id),
                    "`{word}` alone finds `{id}`, the phrase containing it does not: {phrase:?}"
                );
            }
        }
        assert!(phrase.len() >= 2, "{phrase:?}");
    }

    /// A licence is not searchable, and leaving the FIELD out did not make that
    /// true. Measured in the Browse-extensions modal on 2026-09-12 against the
    /// live 37-entry registry, with the field already gone: `PACS` → 31 of 37,
    /// `pac` → 31, `apache` → 31, `Apache-2.0` → 32, empty → 37, `zzzznope` → 0.
    /// The three counts agreeing is the identification — `PACS` reaches `pac`
    /// through the plural fallback, `pac` is inside `apache`, and 31 rows
    /// republish `Apache-2.0` as one of their own TAG chips, which are searched.
    /// None of the 31 was about PACS.
    ///
    /// What this must NOT do is narrow the substring rule: `pac` is inside
    /// "PacBio", "package" and "workspace", and those hits stay.
    #[test]
    fn a_licence_republished_as_a_label_is_not_searchable_through_it() {
        let catalog = MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY).unwrap();

        // A word of a licence, as a whole label. Spelled out here rather than
        // taken from `catalog_search` so this test cannot be satisfied by the
        // same mistake the fix makes.
        let is_a_licence_word = |license: &str, label: &str| {
            license
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty())
                .any(|word| word.eq_ignore_ascii_case(label))
        };

        // Guard. If the registry stops republishing its licence as a label there
        // is nothing here to refuse, and every assertion below would pass while
        // proving nothing — which is exactly how the fix before this one looked
        // covered. Three counts, because there are three label paths.
        let tagged_extensions = catalog
            .browse_extensions(ProviderTier::Private)
            .iter()
            .filter(|entry| {
                entry
                    .tags
                    .iter()
                    .any(|tag| tag.eq_ignore_ascii_case(&entry.license))
            })
            .count();
        let tagged_skills = catalog
            .browse_skills()
            .iter()
            .filter(|entry| {
                entry
                    .tags
                    .iter()
                    .any(|tag| tag.eq_ignore_ascii_case(&entry.license))
            })
            .count();
        let keyworded_skills = catalog
            .browse_skills()
            .iter()
            .filter(|entry| {
                entry
                    .keywords
                    .iter()
                    .any(|keyword| is_a_licence_word(&entry.license, keyword))
            })
            .count();
        assert!(
            tagged_extensions >= 2 && tagged_skills >= 2 && keyworded_skills >= 2,
            "the shipped registry no longer republishes its licence as a label \
             (extensions tagged {tagged_extensions}, skills tagged {tagged_skills}, skills \
             keyworded {keyworded_skills}) — this test would pass vacuously"
        );

        // `apache` occurs nowhere in the registry except each entry's own
        // licence, so it finds nothing at all. Measured before the fix: 31
        // extensions and 49 skills, none of them about Apache anything.
        let extension_ids = |search: &CatalogSearch<'_, MarketplaceExtensionDescriptor>| {
            search
                .hits
                .iter()
                .map(|hit| hit.entry.registry_id.clone())
                .collect::<Vec<String>>()
        };
        assert_eq!(
            extension_ids(&catalog.search_extensions(ProviderTier::Private, "apache")),
            Vec::<String>::new()
        );
        assert_eq!(
            skill_ids(&catalog.search_skills("apache")),
            Vec::<String>::new()
        );

        // The query as the QA run typed it. The plural fallback and the
        // substring rule both stay: a skill that really says PACS is found, and
        // a skill whose only `pac` was `Apache-2.0` is not.
        let pacs = skill_ids(&catalog.search_skills("PACS"));
        assert!(
            pacs.contains(&"biomedical-imaging-pathology".to_owned()),
            "a skill whose keywords say `pacs` must still be found: {pacs:?}"
        );
        assert!(
            pacs.contains(&"long-read-sequencing".to_owned()),
            "`pac` inside `PacBio` is the substring rule working, not the defect: {pacs:?}"
        );
        for licence_only in ["empirical-research-router", "causal-identification-gates"] {
            assert!(
                !pacs.contains(&licence_only.to_owned()),
                "`{licence_only}`'s only `pac` is its `Apache-2.0` label: {pacs:?}"
            );
        }
        let pacs_extensions =
            extension_ids(&catalog.search_extensions(ProviderTier::Private, "PACS"));
        for licence_only in ["benchlingagent", "dnanexusagent", "protocolsioagent"] {
            assert!(
                !pacs_extensions.contains(&licence_only.to_owned()),
                "`{licence_only}` is not about PACS; its only `pac` is `Apache-2.0`: \
                 {pacs_extensions:?}"
            );
        }

        // The browse case is untouched — the licence label is dropped from what
        // is SEARCHED, not from the catalog.
        assert_eq!(
            catalog.search_skills("").len(),
            catalog.browse_skills().len()
        );
        assert_eq!(
            catalog.search_extensions(ProviderTier::Private, "").len(),
            catalog.browse_extensions(ProviderTier::Private).len()
        );
    }

    /// A three-letter query is not the whole shelf. Measured in the
    /// Browse-extensions modal on 2026-09-12 against the shipped 37-entry
    /// registry, and reproduced here before the fix: `lab` → **37 of 37**, `gen`
    /// → 36, `age` → 36. Per hit, 32 of `lab`'s matched only as an infix of
    /// `baranzinilab` (the organization) and 33 each of `gen`'s and `age`'s only
    /// as an infix of `…Agent` in the extension's own NAME — so this is a rule,
    /// not a field: dropping `organization` fixes one of the three and no
    /// catalog can drop a name. See `catalog_search::substantial_infix`.
    ///
    /// The counts below are upper bounds rather than equalities: a new extension
    /// whose prose says "lab" must not fail this test. What it pins is that the
    /// answer is a handful and not the shelf, and that the three names the shelf
    /// is browsed BY survive intact.
    #[test]
    fn a_three_letter_query_does_not_return_the_whole_extension_shelf() {
        let catalog = MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY).unwrap();
        let shelf = catalog.browse_extensions(ProviderTier::Private).len();
        // The shelf shrinks and grows as extensions are withdrawn, retired and restored
        // (37 when this was measured, 27 after the 2026-11-21 key-binding withdrawal, 28 after
        // the November 2026 refresh), so the floors below are relative: enough entries that a
        // handful is not the shelf.
        assert!(shelf >= 20, "measured against 37 entries; now {shelf}");

        // Guard: the words the flood came through are still in the catalog, so a
        // pass here means the rule refused them rather than the registry having
        // stopped saying them.
        let names = catalog
            .browse_extensions(ProviderTier::Private)
            .iter()
            .filter(|entry| entry.filename.to_lowercase().contains("agent"))
            .count();
        let orgs = catalog
            .browse_extensions(ProviderTier::Private)
            .iter()
            .filter(|entry| entry.organization.to_lowercase().contains("baranzinilab"))
            .count();
        assert!(
            names * 2 >= shelf && orgs * 2 >= shelf,
            "the shelf no longer says `Agent` ({names}) or `BaranziniLab` ({orgs}), so this test \
             would pass vacuously"
        );

        for (query, was) in [("lab", 37), ("gen", 36), ("age", 36)] {
            let now = catalog
                .search_extensions(ProviderTier::Private, query)
                .len();
            // Ten, not eight, since the November 2026 refresh: `gen` is more than
            // half of the word `Agent`, so every card NAMED "… Agent" as a word
            // answers it, and the refresh added two (gptr Agent, Open Computer Use
            // Agent). Still a handful, which is what this pins.
            assert!(
                now <= 10,
                "`{query}` returned {now} of {shelf}; it returned {was} before an unanchored \
                 match had to be four characters or half its word"
            );
        }

        // What a visitor actually browses this shelf by, all three of which
        // reach their entries as WHOLE words and so are untouched.
        let ids = |query: &str| -> Vec<String> {
            catalog
                .search_extensions(ProviderTier::Private, query)
                .hits
                .iter()
                .map(|hit| hit.entry.registry_id.clone())
                .collect()
        };
        // The old name still finds the renamed card, through its "Replaces SPOKEAgent." sentence.
        assert_eq!(ids("SPOKEAgent"), ["spoke"]);
        assert_eq!(ids("BaranziniLab").len(), orgs, "the lab, by its own name");
        let ucsf = ids("UCSF");
        assert!(
            ucsf.len() >= 2
                && ucsf.contains(&"cdw".to_owned())
                && ucsf.contains(&"ucsfomop".to_owned()),
            "UCSF by name: {ucsf:?}"
        );
    }

    /// A curation bucket is not a search term. Measured on the shipped registry
    /// before the fix: `core` → 59 of 129 skills, `cor` → 59, `ore` → 61,
    /// `biomedical` → 65, because `Core` is the category of 57 rows and
    /// `Biomedical` of 63. It is the licence's defect one field on, and it is
    /// also where the three copies of this matcher had drifted: the website never
    /// searched the field, so the desktop modal and the model's tool answered a
    /// query the website did not. Every surface offers the category as a control
    /// instead.
    #[test]
    fn a_skills_category_is_a_filter_control_and_not_a_searched_field() {
        let catalog = MarketplaceCatalog::from_bytes(EMBEDDED_REGISTRY).unwrap();
        let shelf = catalog.browse_skills().len();

        // Guard, again: the buckets have to be big for the refusal to mean
        // anything, and these are the counts the numbers above were measured at.
        for bucket in ["Core", "Biomedical"] {
            let rows = catalog
                .browse_skills()
                .iter()
                .filter(|entry| entry.category == bucket)
                .count();
            assert!(
                rows * 3 >= shelf,
                "`{bucket}` names only {rows} of {shelf} skills, so searching it would no longer \
                 return most of the shelf and this test would pass vacuously"
            );
        }

        // Every skill the bucket's own name still finds says that word itself.
        for (query, was) in [("core", 59), ("biomedical", 65), ("developer", 9)] {
            let hits = skill_ids(&catalog.search_skills(query));
            assert!(
                hits.len() * 4 < shelf,
                "`{query}` returned {} of {shelf} (was {was})",
                hits.len()
            );
            for id in &hits {
                let entry = catalog.resolve_skill_for_install(id).unwrap();
                let said_elsewhere = [
                    entry.registry_id.as_str(),
                    entry.name.as_str(),
                    entry.description.as_str(),
                ]
                .into_iter()
                .chain(entry.tags.iter().map(String::as_str))
                .chain(entry.keywords.iter().map(String::as_str))
                .any(|text| text.to_lowercase().contains(query));
                assert!(
                    said_elsewhere,
                    "`{id}` matched `{query}` through nothing but its category"
                );
            }
        }
        // Browsing is untouched: the category is dropped from what is SEARCHED,
        // not from the catalog — it is still what the modal groups by.
        assert_eq!(catalog.search_skills("").len(), shelf);
    }

    /// The extension catalog shares the matcher, and the caller filter runs
    /// before the ranking: a public caller's multi-word query can match the
    /// private row's words and still never be shown it.
    #[test]
    fn a_multi_word_extension_query_ranks_only_what_the_caller_may_see() {
        let catalog = MarketplaceCatalog::from_bytes(&registry("public")).unwrap();
        let ids = |caller| -> Vec<String> {
            catalog
                .search_extensions(caller, "private fixture")
                .hits
                .iter()
                .map(|hit| hit.entry.registry_id.clone())
                .collect()
        };
        assert_eq!(ids(ProviderTier::Public), ["public-agent"]);
        assert_eq!(
            ids(ProviderTier::Private),
            ["private-agent", "public-agent"],
            "the row matching both terms ranks first"
        );
    }

    #[test]
    fn a_later_public_registry_row_cannot_lower_learned_private_authority() {
        let mut lowered: serde_json::Value = serde_json::from_slice(&registry("public")).unwrap();
        let entry = &mut lowered["extensions"][0];
        entry["id"] = json!("live-ratchet-fixture");
        entry["download"] = json!("https://github.com/example/public-agent/releases/download/v1.2.3/live-ratchet-fixture.brxt");
        entry["filename"] = json!("live-ratchet-fixture.brxt");
        crate::privacy::registry_live::insert_test_authority(
            "live-ratchet-fixture",
            Some(BTreeSet::from(["ucsf".to_owned()])),
        );

        let catalog =
            MarketplaceCatalog::from_bytes(&serde_json::to_vec(&lowered).unwrap()).unwrap();
        assert!(matches!(
            catalog.resolve_extension_for_install("live-ratchet-fixture", ProviderTier::Public),
            Err(MarketplaceError::ExtensionUnavailableForCaller { .. })
        ));
        let private = catalog
            .resolve_extension_for_install("live-ratchet-fixture", ProviderTier::Private)
            .unwrap();
        assert_eq!(private.privacy, ProviderTier::Private);
    }

    #[test]
    fn malformed_hostile_and_oversized_registries_are_rejected() {
        let mut malformed: serde_json::Value = serde_json::from_slice(&registry("public")).unwrap();
        malformed["extensions"][0]["download"] = json!("http://127.0.0.1/private.brxt");
        assert!(MarketplaceCatalog::from_bytes(&serde_json::to_vec(&malformed).unwrap()).is_err());

        malformed = serde_json::from_slice(&registry("public")).unwrap();
        malformed["extensions"][0]["id"] = json!("private-agent");
        assert!(MarketplaceCatalog::from_bytes(&serde_json::to_vec(&malformed).unwrap()).is_err());

        malformed = serde_json::from_slice(&registry("public")).unwrap();
        malformed["extensions"][0]["affiliation"] = json!(["ucsf"]);
        assert!(MarketplaceCatalog::from_bytes(&serde_json::to_vec(&malformed).unwrap()).is_err());

        assert!(matches!(
            MarketplaceCatalog::from_bytes(&vec![b' '; MAX_REGISTRY_BYTES + 1]),
            Err(MarketplaceError::RegistryTooLarge { .. })
        ));
    }

    #[tokio::test]
    async fn live_offline_stale_and_malformed_fetches_preserve_last_good() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("registry-last-good.json");
        let embedded = registry("public");

        let live = load_with(
            &FakeFetcher::bytes(registry("public")),
            &cache,
            &embedded,
            false,
        )
        .await
        .unwrap();
        assert_eq!(live.source, MarketplaceCatalogSource::Live);
        assert!(!live.is_stale());
        assert!(cache.is_file());

        let cached = std::fs::read(&cache).unwrap();
        let offline = load_with(&FakeFetcher::offline(), &cache, &embedded, false)
            .await
            .unwrap();
        assert_eq!(offline.source, MarketplaceCatalogSource::LastGood);
        assert!(offline.is_stale());

        let malformed = load_with(
            &FakeFetcher::bytes(br#"{\"not\":\"a registry\"}"#.to_vec()),
            &cache,
            &embedded,
            false,
        )
        .await
        .unwrap();
        assert_eq!(malformed.source, MarketplaceCatalogSource::LastGood);
        assert_eq!(std::fs::read(&cache).unwrap(), cached);

        let oversized = load_with(
            &FakeFetcher::bytes(vec![b' '; MAX_REGISTRY_BYTES + 1]),
            &cache,
            &embedded,
            false,
        )
        .await
        .unwrap();
        assert_eq!(oversized.source, MarketplaceCatalogSource::LastGood);
        assert_eq!(std::fs::read(&cache).unwrap(), cached);

        std::fs::write(&cache, b"corrupt").unwrap();
        let fallback = load_with(&FakeFetcher::offline(), &cache, &embedded, false)
            .await
            .unwrap();
        assert_eq!(fallback.source, MarketplaceCatalogSource::Embedded);
    }
}
