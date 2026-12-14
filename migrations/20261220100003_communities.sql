create table communities (
    id            uuid primary key default uuidv7(),
    name          text not null,
    subdomain     text not null unique,
    address       text,
    welcome_text  text,
    syndic_name   text,
    logo_file_id  uuid,          -- FK ajoutée après stored_files (référence circulaire)
    created_at    timestamptz not null default now(),
    created_by    uuid not null references users (id),

    constraint communities_name_length check (char_length(btrim(name)) between 1 and 120),
    -- Sous-domaine déjà normalisé (règles de decisions.md) : a–z, 0–9, tirets internes, ≤ 63.
    constraint communities_subdomain_format check (
        subdomain ~ '^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$'
        and subdomain not like '%--%'
    ),
    constraint communities_subdomain_not_reserved check (
        subdomain not in ('www', 'app', 'admin', 'api', 'mail', 'smtp', 'static',
                          'assets', 'status', 'docs', 'help', 'support', 'blog')
    ),
    constraint communities_welcome_length check (char_length(welcome_text) <= 2000)
);
