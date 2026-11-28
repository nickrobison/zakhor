//! Typed vocabulary schema — the single source of truth for Zakhor's ontology.
//!
//! The IRI factories in [`super::iri`] mint class/property IRIs, and the const
//! tables below (`CLASSES`, `PROPERTIES`) are the authoritative shape of those
//! terms (name, domain, range). The storage layer renders
//! [`crate::storage::schema::ontology_file_content`] from these tables into the
//! Turtle/N3 ontology written into the store, so the store ontology can never
//! drift from the declared vocabulary again.

/// Namespace every Zakhor class and property lives under.
pub const ZAKHOR_NS: &str = "http://zakhor/ns/";

/// A class declared in the ontology.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClassDef {
    /// Local name under [`ZAKHOR_NS`], e.g. `Entity`.
    pub name: &'static str,
    /// Human-readable label, e.g. `Entity`.
    pub label: &'static str,
}

impl ClassDef {
    /// Full IRI of the class.
    pub fn iri(&self) -> String {
        format!("{ZAKHOR_NS}{}", self.name)
    }
}

/// A class reference used as a property domain or range.
///
/// `ClassRef::Resource` means the term can link an instance IRI or an embedded
/// literal; concrete Zakhor classes name a domain or range instance class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassRef {
    Resource,
    Entity,
    Decision,
    Project,
    Repository,
    Issue,
    Constraint,
    Observation,
    ToolCall,
    CodeContainer,
    CodeSymbol,
}

impl ClassRef {
    /// Turtle-style token for this class reference, e.g. `rdfs:Resource` or `zakhor:Decision`.
    pub fn token(&self) -> &'static str {
        match self {
            Self::Resource => "rdfs:Resource",
            Self::Entity => "zakhor:Entity",
            Self::Decision => "zakhor:Decision",
            Self::Project => "zakhor:Project",
            Self::Repository => "zakhor:Repository",
            Self::Issue => "zakhor:Issue",
            Self::Constraint => "zakhor:Constraint",
            Self::Observation => "zakhor:Observation",
            Self::ToolCall => "zakhor:ToolCall",
            Self::CodeContainer => "zakhor:CodeContainer",
            Self::CodeSymbol => "zakhor:CodeSymbol",
        }
    }
}

/// An XSD datatype used as a property range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XsdToken {
    String,
    Integer,
    Double,
    Boolean,
    Date,
    DateTime,
}

impl XsdToken {
    /// Turtle-style token for this datatype, e.g. `xsd:string`.
    pub fn token(&self) -> &'static str {
        match self {
            Self::String => "xsd:string",
            Self::Integer => "xsd:integer",
            Self::Double => "xsd:double",
            Self::Boolean => "xsd:boolean",
            Self::Date => "xsd:date",
            Self::DateTime => "xsd:dateTime",
        }
    }
}

/// The range of a property: either a class or an XSD datatype.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyRange {
    Class(ClassRef),
    Xsd(XsdToken),
}

impl PropertyRange {
    /// Turtle-style token for this range, e.g. `zakhor:Entity` or `xsd:string`.
    pub fn token(&self) -> &'static str {
        match self {
            Self::Class(class_ref) => class_ref.token(),
            Self::Xsd(xsd_token) => xsd_token.token(),
        }
    }
}

/// A property declared in the ontology.
///
/// `domain`/`range` are typed (see [`ClassRef`] and [`PropertyRange`]); the
/// stringly-typed Turtle tokens are only materialized via [`PropertyRange::token`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropertyDef {
    /// Local name under [`ZAKHOR_NS`], e.g. `hasEntity`.
    pub name: &'static str,
    /// Human-readable label, e.g. `hasEntity`.
    pub label: &'static str,
    /// Domain class, e.g. [`ClassRef::Resource`] or [`ClassRef::Decision`].
    pub domain: ClassRef,
    /// Range class or datatype, e.g. [`PropertyRange::Class`] or [`PropertyRange::Xsd`].
    pub range: PropertyRange,
}

impl PropertyDef {
    /// Full IRI of the property.
    pub fn iri(&self) -> String {
        format!("{ZAKHOR_NS}{}", self.name)
    }
}

/// Every class the ontology declares, in emission order.
pub const CLASSES: &[ClassDef] = &[
    ClassDef {
        name: "Entity",
        label: "Entity",
    },
    ClassDef {
        name: "Decision",
        label: "Decision",
    },
    ClassDef {
        name: "Project",
        label: "Project",
    },
    ClassDef {
        name: "Repository",
        label: "Repository",
    },
    ClassDef {
        name: "Issue",
        label: "Issue",
    },
    ClassDef {
        name: "Constraint",
        label: "Constraint",
    },
    ClassDef {
        name: "Observation",
        label: "Observation",
    },
    ClassDef {
        name: "ToolCall",
        label: "ToolCall",
    },
    ClassDef {
        name: "CodeContainer",
        label: "CodeContainer",
    },
    ClassDef {
        name: "CodeSymbol",
        label: "CodeSymbol",
    },
];

/// Every schema property declared in the ontology, in emission order.
pub const PROPERTIES: &[PropertyDef] = &[
    PropertyDef {
        name: "hasEntity",
        label: "hasEntity",
        domain: ClassRef::Resource,
        range: PropertyRange::Class(ClassRef::Entity),
    },
    PropertyDef {
        name: "hasRelation",
        label: "hasRelation",
        domain: ClassRef::Resource,
        range: PropertyRange::Class(ClassRef::Resource),
    },
    PropertyDef {
        name: "provenanceGraph",
        label: "provenanceGraph",
        domain: ClassRef::Resource,
        range: PropertyRange::Class(ClassRef::Resource),
    },
    PropertyDef {
        name: "decisionContext",
        label: "decisionContext",
        domain: ClassRef::Decision,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "decisionOutcome",
        label: "decisionOutcome",
        domain: ClassRef::Decision,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "alternative",
        label: "alternative",
        domain: ClassRef::Decision,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "decisionRationale",
        label: "decisionRationale",
        domain: ClassRef::Decision,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "decisionStatus",
        label: "decisionStatus",
        domain: ClassRef::Decision,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "conflictsWith",
        label: "conflictsWith",
        domain: ClassRef::Decision,
        range: PropertyRange::Class(ClassRef::Resource),
    },
    PropertyDef {
        name: "dependsOn",
        label: "dependsOn",
        domain: ClassRef::Decision,
        range: PropertyRange::Class(ClassRef::Resource),
    },
    PropertyDef {
        name: "supersedes",
        label: "supersedes",
        domain: ClassRef::Decision,
        range: PropertyRange::Class(ClassRef::Resource),
    },
    PropertyDef {
        name: "belongsToProject",
        label: "belongsToProject",
        domain: ClassRef::Resource,
        range: PropertyRange::Class(ClassRef::Project),
    },
    PropertyDef {
        name: "belongsToRepository",
        label: "belongsToRepository",
        domain: ClassRef::Resource,
        range: PropertyRange::Class(ClassRef::Repository),
    },
    PropertyDef {
        name: "evidenceFor",
        label: "evidenceFor",
        domain: ClassRef::Resource,
        range: PropertyRange::Class(ClassRef::Resource),
    },
    PropertyDef {
        name: "toolName",
        label: "toolName",
        domain: ClassRef::ToolCall,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "toolArguments",
        label: "toolArguments",
        domain: ClassRef::ToolCall,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "sessionId",
        label: "sessionId",
        domain: ClassRef::ToolCall,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "timestamp",
        label: "timestamp",
        domain: ClassRef::ToolCall,
        range: PropertyRange::Xsd(XsdToken::Integer),
    },
    PropertyDef {
        name: "graphImportance",
        label: "graphImportance",
        domain: ClassRef::Resource,
        range: PropertyRange::Xsd(XsdToken::Double),
    },
    PropertyDef {
        name: "provenanceQuality",
        label: "provenanceQuality",
        domain: ClassRef::Resource,
        range: PropertyRange::Xsd(XsdToken::Double),
    },
    PropertyDef {
        name: "codeLocation",
        label: "codeLocation",
        domain: ClassRef::Resource,
        range: PropertyRange::Class(ClassRef::Resource),
    },
    PropertyDef {
        name: "codeLanguage",
        label: "codeLanguage",
        domain: ClassRef::CodeContainer,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "codeSymbolKind",
        label: "codeSymbolKind",
        domain: ClassRef::CodeSymbol,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "codeLineStart",
        label: "codeLineStart",
        domain: ClassRef::CodeSymbol,
        range: PropertyRange::Xsd(XsdToken::Integer),
    },
    PropertyDef {
        name: "tombstone",
        label: "tombstone",
        domain: ClassRef::Resource,
        range: PropertyRange::Xsd(XsdToken::Boolean),
    },
    PropertyDef {
        name: "observationContent",
        label: "observationContent",
        domain: ClassRef::Observation,
        range: PropertyRange::Xsd(XsdToken::String),
    },
    PropertyDef {
        name: "observationCreatedAt",
        label: "observationCreatedAt",
        domain: ClassRef::Observation,
        range: PropertyRange::Xsd(XsdToken::DateTime),
    },
];

/// FNV-1a 64-bit hash — deterministic across platforms and Rust versions.
pub fn fnv1a64(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Fixed epoch the hash-derived `nrl:lastModified` values are anchored to.
const LAST_MODIFIED_EPOCH_SECS: i64 = 1_767_225_600; // 2026-01-01T00:00:00Z
const LAST_MODIFIED_WINDOW_SECS: u64 = 316_224_000; // ~10 years

/// Civil-from-days algorithm (Howard Hinnant) — days since 1970-01-01 → (y, m, d).
fn civil_from_days(days_since_epoch: i64) -> (i64, i64, i64) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

/// Derive an `xsd:dateTime` last-modified value from a content hash.
///
/// Any change to the canonical schema content changes the hash, which changes
/// the timestamp — so the ontology can never go silently stale.
pub fn derived_last_modified(hash: u64) -> String {
    let secs = LAST_MODIFIED_EPOCH_SECS + hash.rem_euclid(LAST_MODIFIED_WINDOW_SECS) as i64;
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hours = secs_of_day / 3600;
    let minutes = (secs_of_day % 3600) / 60;
    let seconds = secs_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:{seconds:02}Z")
}

/// Hash of the canonical schema content (classes, properties, relation labels).
pub fn canonical_schema_hash(relation_labels: &[String]) -> u64 {
    let mut content = String::with_capacity(1024);
    content.push_str("zakhor-ontology-v1\n");
    for class in CLASSES {
        content.push_str(&format!("class {} label {}\n", class.name, class.label));
    }
    for prop in PROPERTIES {
        content.push_str(&format!(
            "property {} label {} domain {} range {}\n",
            prop.name,
            prop.label,
            prop.domain.token(),
            prop.range.token()
        ));
    }
    for label in relation_labels {
        content.push_str(&format!("relation {label}\n"));
    }
    fnv1a64(&content)
}

/// The `nrl:lastModified` value for the ontology generated from `relation_labels`.
pub fn ontology_last_modified(relation_labels: &[String]) -> String {
    derived_last_modified(canonical_schema_hash(relation_labels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a64_is_deterministic_and_collides_in_own_hash_space() {
        assert_eq!(fnv1a64("abc"), fnv1a64("abc"));
        assert_ne!(fnv1a64("abc"), fnv1a64("abd"));
    }

    #[test]
    fn fnv1a64_detects_schema_changes() {
        let mut labels = vec!["worksAt".to_string()];
        let base = canonical_schema_hash(&labels);
        labels.push("locatedIn".to_string());
        assert_ne!(base, canonical_schema_hash(&labels));
    }

    #[test]
    fn derived_last_modified_is_valid_xsd_date_time() {
        assert_eq!(derived_last_modified(0), "2026-01-01T00:00:00Z");
        let ts = derived_last_modified(1);
        // YYYY-MM-DDTHH:MM:SSZ
        assert_eq!(ts.len(), 20, "bad timestamp length: {ts}");
        assert!(ts.starts_with("2026-"), "anchored near epoch: {ts}");
        assert!(ts.ends_with('Z'), "must end in Z: {ts}");
    }

    #[test]
    fn ontology_last_modified_is_deterministic() {
        let labels = vec!["worksAt".to_string()];
        assert_eq!(
            ontology_last_modified(&labels),
            ontology_last_modified(&labels)
        );
        let other_labels = vec!["worksAt".to_string(), "locatedIn".to_string()];
        assert_ne!(
            ontology_last_modified(&labels),
            ontology_last_modified(&other_labels)
        );
    }

    #[test]
    fn class_refs_round_trip_through_tokens() {
        assert_eq!(ClassRef::Resource.token(), "rdfs:Resource");
        assert_eq!(ClassRef::Decision.token(), "zakhor:Decision");
        assert_eq!(ClassRef::CodeSymbol.token(), "zakhor:CodeSymbol");
    }

    #[test]
    fn xsd_tokens_round_trip_through_tokens() {
        assert_eq!(XsdToken::String.token(), "xsd:string");
        assert_eq!(XsdToken::Integer.token(), "xsd:integer");
        assert_eq!(XsdToken::Double.token(), "xsd:double");
        assert_eq!(XsdToken::Boolean.token(), "xsd:boolean");
        assert_eq!(XsdToken::Date.token(), "xsd:date");
        assert_eq!(XsdToken::DateTime.token(), "xsd:dateTime");
    }

    #[test]
    fn property_ranges_resolve_to_their_tokens() {
        assert_eq!(
            PropertyRange::Class(ClassRef::Entity).token(),
            "zakhor:Entity"
        );
        assert_eq!(PropertyRange::Xsd(XsdToken::Double).token(), "xsd:double");
        assert_eq!(
            PropertyRange::Class(ClassRef::Resource).token(),
            "rdfs:Resource"
        );
    }
}
