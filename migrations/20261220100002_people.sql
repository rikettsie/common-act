create table users (
    id             uuid primary key default uuidv7(),
    email          citext unique,
    first_name     text,
    last_name      text,
    created_at     timestamptz not null default now(),
    anonymized_at  timestamptz,

    constraint users_email_format
        check (email is null or email ~ '^[^@\s]+@[^@\s]+\.[^@\s]+$'),
    -- RGPD : un compte anonymisé n'a plus ni e-mail ni nom ; un compte actif les a tous.
    constraint users_anonymized_consistency check (
        (anonymized_at is null
            and email is not null and first_name is not null and last_name is not null)
        or (anonymized_at is not null
            and email is null and first_name is null and last_name is null)
    ),
    constraint users_names_not_blank check (
        (first_name is null or char_length(btrim(first_name)) between 1 and 100)
        and (last_name is null or char_length(btrim(last_name)) between 1 and 100)
    )
);

create table platform_admins (
    user_id     uuid primary key references users (id),
    granted_at  timestamptz not null default now()
);
