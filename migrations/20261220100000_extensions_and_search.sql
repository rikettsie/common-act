create extension if not exists citext;
create extension if not exists btree_gist;
create extension if not exists unaccent;

-- Recherche plein texte en français, sans accents : « fuite » trouve « fuites », « electricite » trouve « électricité ».
create text search configuration fr_unaccent (copy = french);
alter text search configuration fr_unaccent
    alter mapping for hword, hword_part, word with unaccent, french_stem;
