use domino_core::ops::search as ops;

use crate::registry::{Effect, Feature, Registry};

pub fn register(r: &mut Registry) {
    r.add(
        "search_formula",
        Effect::ReadOnly,
        "Finds documents with a Notes selection formula (NSFSearch), e.g. `Form = \"Order\" & Total > 100`. \
         Formulas with side effects or configuration access (@SetField, FIELD x :=, @MailSend, @Command, \
         @Environment, ...) are refused. Returns NoteIDs, UNIDs, modified times and requested item values; \
         truncated=true when more matches exist than limit.",
        ops::formula_search,
    );
    r.add(
        "dql_query",
        Effect::ReadOnly,
        "Runs a Domino Query Language query (NSFQueryDBExt2), e.g. `Form = 'Order' and Total > ?min` with \
         arguments {\"min\": 100}. Scan and time limits come from [query] configuration. Queries that use view \
         columns ('View'.Column) or @formulas need the design catalog (see dql_catalog). explain=true adds the plan.",
        ops::dql_query,
    );
    r.add(
        "dql_explain",
        Effect::ReadOnly,
        "Returns the DQL query plan with scan counts. The query is executed within the [query] limits to produce \
         the plan (the runtime returns no plan in plan-only mode); results are discarded.",
        ops::dql_explain,
    );
    r.add(
        "dql_validate",
        Effect::ReadOnly,
        "Checks DQL syntax without planning or running the query; returns valid=false with the parser message.",
        ops::dql_validate,
    );
    r.add(
        "dql_catalog",
        Effect::Write,
        "Builds the database's DQL design catalog (needed for 'View'.Column terms); refresh_only=true only \
         refreshes an existing catalog and does not create one. Writes design catalog data into the database.",
        ops::dql_catalog,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "search_fulltext",
        Effect::ReadOnly,
        "Full-text search (FTSearch) with Domino query syntax (words, \"phrases\", wildcards, AND/OR/NOT, \
         [Field] = value). Requires a full-text index for useful performance; results carry relevance scores.",
        ops::ft_search,
    );
    r.add(
        "database_ft_index",
        Effect::Write,
        "Creates or updates the database full-text index (FTIndex); rebuild=true re-indexes from scratch. Can take \
         a long time on large databases.",
        ops::ft_index,
    )
    .feature(Feature::DesignWrites);
}
