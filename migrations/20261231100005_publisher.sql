-- The platform's publisher (0046), shown on the legal notice and the home
-- page: one row, set in production by `admin set-publisher`, never written
-- in the repository. And a platform history, append-only like the others.

create table platform_publisher (
    singleton      boolean primary key default true,
    name           text not null,
    address        text,
    rna            text,
    director       text not null,
    contact_email  citext not null,
    -- The host, as the legal notice must name it: name, address, phone.
    host           text not null,
    updated_at     timestamptz not null default now(),
    updated_by     uuid not null references users (id),

    constraint platform_publisher_one_row check (singleton),
    constraint platform_publisher_name check (char_length(btrim(name)) between 1 and 200),
    constraint platform_publisher_address check (
        address is null or char_length(btrim(address)) between 1 and 300),
    constraint platform_publisher_rna check (rna is null or rna ~ '^W[0-9]{9}$'),
    constraint platform_publisher_director check (char_length(btrim(director)) between 1 and 120),
    constraint platform_publisher_host check (char_length(btrim(host)) between 1 and 400)
);

create table platform_events (
    id             bigint generated always as identity primary key,
    created_at     timestamptz not null default now(),
    actor_user_id  uuid references users (id),
    kind           text not null,
    data           jsonb not null default '{}',

    constraint platform_events_kind check (kind in ('publisher_changed'))
);

revoke update, delete, truncate on platform_events from common_act_app;
