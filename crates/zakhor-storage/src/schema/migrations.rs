//! Generate Turtle/N3 ontology content for use with Tracker SPARQL store.

use oxrdf::vocab::rdf;
use oxrdf::{Literal, NamedNodeRef, TermRef, TripleRef};
use oxttl::TurtleSerializer;

/// NRL namespace used by the generated ontology.
const NRL_IRI: &str = "http://tracker.api.gnome.org/ontology/v3/nrl#";
/// Zakhor class/property namespace.
const ZAKHOR_IRI: &str = "http://zakhor/ns/";
/// Dedicated relation-namespace prefix for extracted relation predicates.
const ZREL_IRI: &str = "http://zakhor/ns/relation/";
/// RDF schema namespace.
const RDFS_IRI: &str = "http://www.w3.org/2000/01/rdf-schema#";
/// RDF type namespace.
const RDF_IRI: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// XSD namespace.
const XSD_IRI: &str = "http://www.w3.org/2001/XMLSchema#";

const NAL_RESOURCE: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2000/01/rdf-schema#Resource");
const NAL_CLASS: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2000/01/rdf-schema#Class");
const NAL_LABEL: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2000/01/rdf-schema#label");
const NAL_DOMAIN: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2000/01/rdf-schema#domain");
const NAL_RANGE: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2000/01/rdf-schema#range");
const NAL_SUBCLASS_OF: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2000/01/rdf-schema#subClassOf");
const NAL_NRL_NAMESPACE: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://tracker.api.gnome.org/ontology/v3/nrl#Namespace");
const NAL_NRL_ONTOLOGY: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://tracker.api.gnome.org/ontology/v3/nrl#Ontology");
const NAL_NRL_PREFIX: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://tracker.api.gnome.org/ontology/v3/nrl#prefix");
const NAL_NRL_LAST_MODIFIED: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://tracker.api.gnome.org/ontology/v3/nrl#lastModified");
const NAL_XSD_STRING: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2001/XMLSchema#string");
const NAL_XSD_INTEGER: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2001/XMLSchema#integer");
const NAL_XSD_DOUBLE: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2001/XMLSchema#double");
const NAL_XSD_BOOLEAN: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2001/XMLSchema#boolean");
const NAL_XSD_DATE_TIME: NamedNodeRef<'static> =
    NamedNodeRef::new_unchecked("http://www.w3.org/2001/XMLSchema#dateTime");

/// Emit one triple into the Turtle serializer.
fn emit<'a>(
    serializer: &mut oxttl::turtle::WriterTurtleSerializer<Vec<u8>>,
    subject: impl Into<oxrdf::NamedOrBlankNodeRef<'a>>,
    predicate: impl Into<oxrdf::NamedNodeRef<'a>>,
    object: impl Into<TermRef<'a>>,
) {
    serializer
        .serialize_triple(TripleRef::new(subject, predicate, object))
        .expect("serialize ontology triple");
}

/// Generate Turtle/N3 ontology content for use with Tracker SPARQL store.
///
/// Renders the canonical Zakhor ontology from
/// [`zakhor_common::vocab::schema`] (`CLASSES` / `PROPERTIES`) into the
/// `nrl:Namespace, nrl:Ontology` declarations Tracker expects, plus the
/// relation properties for the extraction pipeline's configured labels.
///
/// `relation_labels` are the extraction pipeline's configured relation labels:
/// each gets a property under the dedicated `zrel:` namespace
/// (`http://zakhor/ns/relation/{label}`) so `extract_and_store` can persist
/// predicted relations as plain subject/predicate/object triples. Tracker
/// rejects `INSERT DATA` whose predicate is not a declared property, and
/// property IRIs must resolve under a declared prefix — hence the dedicated
/// namespace rather than nesting under `zakhor:`. The labels are always a
/// superset of what the extractor can predict (they are what the extractor is
/// prompted with), so a predicted relation can never hit an undeclared
/// property.
pub fn ontology_file_content(relation_labels: &[String]) -> String {
    let mut serializer = TurtleSerializer::new()
        .with_prefix("rdf", RDF_IRI)
        .expect("valid RDF namespace")
        .with_prefix("rdfs", RDFS_IRI)
        .expect("valid RDFS namespace")
        .with_prefix("xsd", XSD_IRI)
        .expect("valid XSD namespace")
        .with_prefix("nrl", NRL_IRI)
        .expect("valid NRL namespace")
        .with_prefix("zakhor", ZAKHOR_IRI)
        .expect("valid Zakhor namespace")
        .with_prefix("zrel", ZREL_IRI)
        .expect("valid Zrel namespace")
        .for_writer(Vec::new());

    let last_modified = zakhor_common::vocab::schema::ontology_last_modified(relation_labels);

    // -- Ontology declarations -------------------------------------------------
    // `nrl:lastModified` is derived from the canonical schema content hash, so
    // any schema change automatically bumps the timestamp — existing installs
    // can never keep silently stale ontologies.
    emit(
        &mut serializer,
        NamedNodeRef::new_unchecked(ZAKHOR_IRI),
        rdf::TYPE,
        NAL_NRL_NAMESPACE,
    );
    emit(
        &mut serializer,
        NamedNodeRef::new_unchecked(ZAKHOR_IRI),
        rdf::TYPE,
        NAL_NRL_ONTOLOGY,
    );
    emit(
        &mut serializer,
        NamedNodeRef::new_unchecked(ZAKHOR_IRI),
        NAL_NRL_PREFIX,
        &Literal::new_simple_literal("zakhor"),
    );
    emit(
        &mut serializer,
        NamedNodeRef::new_unchecked(ZAKHOR_IRI),
        NAL_NRL_LAST_MODIFIED,
        &Literal::new_typed_literal(&last_modified, NAL_XSD_DATE_TIME),
    );

    emit(
        &mut serializer,
        NamedNodeRef::new_unchecked(ZREL_IRI),
        rdf::TYPE,
        NAL_NRL_NAMESPACE,
    );
    emit(
        &mut serializer,
        NamedNodeRef::new_unchecked(ZREL_IRI),
        rdf::TYPE,
        NAL_NRL_ONTOLOGY,
    );
    emit(
        &mut serializer,
        NamedNodeRef::new_unchecked(ZREL_IRI),
        NAL_NRL_PREFIX,
        &Literal::new_simple_literal("zrel"),
    );
    emit(
        &mut serializer,
        NamedNodeRef::new_unchecked(ZREL_IRI),
        NAL_NRL_LAST_MODIFIED,
        &Literal::new_typed_literal(&last_modified, NAL_XSD_DATE_TIME),
    );

    // -- Class definitions -------------------------------------------------------
    for class in zakhor_common::vocab::schema::CLASSES {
        let class_iri_str = format!("{ZAKHOR_IRI}{}", class.name);
        let class_iri = NamedNodeRef::new_unchecked(&class_iri_str);
        emit(&mut serializer, class_iri, rdf::TYPE, NAL_CLASS);
        emit(
            &mut serializer,
            class_iri,
            NAL_LABEL,
            &Literal::new_language_tagged_literal(class.label, "en").expect("valid language tag"),
        );
        emit(&mut serializer, class_iri, NAL_SUBCLASS_OF, NAL_RESOURCE);
    }

    // -- Property definitions ----------------------------------------------------
    for prop in zakhor_common::vocab::schema::PROPERTIES {
        let prop_iri_str = format!("{ZAKHOR_IRI}{}", prop.name);
        let prop_iri = NamedNodeRef::new_unchecked(&prop_iri_str);
        emit(&mut serializer, prop_iri, rdf::TYPE, rdf::PROPERTY);
        emit(
            &mut serializer,
            prop_iri,
            NAL_LABEL,
            &Literal::new_language_tagged_literal(prop.label, "en").expect("valid language tag"),
        );
        emit(&mut serializer, prop_iri, NAL_DOMAIN, prop.domain);
        emit(&mut serializer, prop_iri, NAL_RANGE, prop.range);
    }

    // -- Relation predicates for extracted relations -----------------------------
    // `extract_and_store` persists a predicted relation as a plain
    // subject/predicate/object triple whose predicate lives in the `relation`
    // namespace (`zakhor_common::vocab::relation_predicate_iri`). Tracker
    // rejects `INSERT DATA` triples whose predicate is not a declared property,
    // so every configured label needs a property here.
    for label in relation_labels {
        let rel_iri_str = format!("{ZREL_IRI}{label}");
        let rel_iri = NamedNodeRef::new_unchecked(&rel_iri_str);
        emit(&mut serializer, rel_iri, rdf::TYPE, rdf::PROPERTY);
        emit(
            &mut serializer,
            rel_iri,
            NAL_LABEL,
            &Literal::new_language_tagged_literal(label, "en").expect("valid language tag"),
        );
        emit(&mut serializer, rel_iri, NAL_DOMAIN, NAL_RESOURCE);
        emit(&mut serializer, rel_iri, NAL_RANGE, NAL_RESOURCE);
    }

    let writer = serializer.finish().expect("flush ontology Turtle writer");
    String::from_utf8(writer).expect("ontology Turtle output should be UTF-8")
}
