-- Search that forgives typos and missing letters (« acsenseur » finds
-- « Ascenseur »): trigrams over the title and description, lowercased and
-- without accents, next to the French full-text search.
create extension if not exists pg_trgm;

-- unaccent() is only STABLE (its dictionary could change), so it cannot
-- feed a generated column; naming the dictionary makes this wrapper safe
-- to declare IMMUTABLE.
create function immutable_unaccent(text) returns text
    language sql immutable parallel safe strict
    as $$ select public.unaccent('public.unaccent'::regdictionary, $1) $$;

alter table subjects
    add column search_text text generated always as (
        lower(immutable_unaccent(title || ' ' || description))
    ) stored;

create index subjects_search_trgm on subjects using gin (search_text gin_trgm_ops);
