use super::escape::{InvalidIri, escape_literal, format_iri};
use super::prefix::{Prefix, prefix_declarations};

/// Typed SPARQL query builder.
///
/// Every method produces a complete SPARQL query string with `PREFIX`
/// declarations and safe literal escaping via `oxrdf::Literal`.
pub struct SparqlBuilder;

impl SparqlBuilder {
    /// Build a `SELECT ?text WHERE { … }` query that retrieves the
    /// `nie:plainTextContent` of an `nie:InformationElement` identified by
    /// `nie:identifier`.
    pub fn select(id: &str) -> String {
        let id_lit = escape_literal(id);
        format!(
            "{}SELECT ?text WHERE {{\n\
             ?id rdf:type nie:InformationElement ;\n\
                 nie:identifier {} ;\n\
                 nie:plainTextContent ?text .\n\
            }}",
            prefix_declarations(),
            id_lit,
        )
    }

    /// Build an `INSERT DATA { … }` query that stores a new
    /// `nie:InformationElement` with a given `uuid` IRI and `text` content.
    pub fn insert_data(uuid: &str, text: &str) -> Result<String, InvalidIri> {
        let uuid_iri = format_iri(uuid)?;
        let uuid_lit = escape_literal(uuid);
        let text_lit = escape_literal(text);
        Ok(format!(
            "{}INSERT DATA {{\n\
             {} rdf:type nie:InformationElement ;\n\
                 nie:identifier {} ;\n\
                 nie:plainTextContent {} .\n\
            }}",
            prefix_declarations(),
            uuid_iri,
            uuid_lit,
            text_lit,
        ))
    }

    /// Build a `DELETE { … } WHERE { … }` query that removes an
    /// `nie:InformationElement` identified by `nie:identifier`.
    pub fn delete_data(id: &str) -> String {
        let id_lit = escape_literal(id);
        format!(
            "{}DELETE {{\n\
             ?id rdf:type nie:InformationElement .\n\
             ?id nie:identifier ?oldId .\n\
             ?id nie:plainTextContent ?oldText .\n\
            }}\n\
            WHERE {{\n\
             ?id rdf:type nie:InformationElement ;\n\
                 nie:identifier {} .\n\
             ?id nie:identifier ?oldId .\n\
             OPTIONAL {{ ?id nie:plainTextContent ?oldText . }}\n\
            }}",
            prefix_declarations(),
            id_lit,
        )
    }

    /// Build a `DELETE { … } INSERT { … } WHERE { … }` query that replaces
    /// the `nie:plainTextContent` of an existing `nie:InformationElement`.
    pub fn delete_insert_where(id: &str, text: &str) -> String {
        let id_lit = escape_literal(id);
        let text_lit = escape_literal(text);
        format!(
            "{}DELETE {{\n\
             ?id nie:plainTextContent ?oldText .\n\
            }}\n\
            INSERT {{\n\
             ?id nie:plainTextContent {} .\n\
            }}\n\
            WHERE {{\n\
             ?id rdf:type nie:InformationElement ;\n\
                 nie:identifier {} ;\n\
             OPTIONAL {{ ?id nie:plainTextContent ?oldText . }}\n\
            }}",
            prefix_declarations(),
            text_lit,
            id_lit,
        )
    }

    /// Build a `DELETE { <s> <p> ?old } INSERT { <s> <p> ?new } WHERE
    /// { <s> <p> ?old . BIND(?old + 1 AS ?new) }` query — an atomic
    /// integer increment on a bound subject, generalizing the
    /// `nie:plainTextContent` replace used by `delete_insert_where`.
    pub fn delete_insert_where_increment(subject: &str, predicate_iri: &str) -> String {
        format!(
            "{}DELETE {{\n <{}> <{}> ?old .\n}}\nINSERT {{\n <{}> <{}> ?new .\n}}\nWHERE {{\n <{}> <{}> ?old .\n             BIND(?old + 1 AS ?new) .\n}}",
            prefix_declarations(),
            subject,
            predicate_iri,
            subject,
            predicate_iri,
            subject,
            predicate_iri,
        )
    }

    /// Build an `INSERT DATA { … }` query with arbitrary triple content.
    ///
    /// `triples` is a raw triple-pattern fragment (prefixed names are resolved
    /// by the `PREFIX` declarations emitted automatically).
    pub fn insert_data_raw(triples: &str) -> String {
        format!("{}INSERT DATA {{\n{}\n}}", prefix_declarations(), triples,)
    }

    /// Build a SELECT query that returns all triples in a specific named graph.
    ///
    /// Generates:
    /// ```sparql
    /// PREFIX ...
    /// SELECT ?s ?p ?o WHERE {
    ///   GRAPH <http://zakhor/ns/graph/{uuid}> { ?s ?p ?o }
    /// }
    /// ```
    pub fn select_graph(observation_uuid: &str) -> String {
        let graph_iri = format!("{}graph/{}", Prefix::ZAKHOR, observation_uuid);
        format!(
            "{}SELECT ?s ?p ?o WHERE {{\n\
             GRAPH <{}> {{ ?s ?p ?o }}\n\
            }}",
            prefix_declarations(),
            graph_iri,
        )
    }
}
