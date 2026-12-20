create table tantieme_keys (
    id            uuid primary key default uuidv7(),
    community_id  uuid not null references communities (id),
    code          text not null,
    label         text not null,

    unique (community_id, code),
    unique (id, community_id),
    constraint tantieme_keys_code_format check (code ~ '^[a-z][a-z0-9_]{0,39}$'),
    constraint tantieme_keys_label_length check (char_length(btrim(label)) between 1 and 80)
);

create table lots (
    id            uuid primary key default uuidv7(),
    community_id  uuid not null references communities (id),
    number        text not null,
    description   text,

    unique (community_id, number),
    unique (id, community_id),
    constraint lots_number_length check (char_length(btrim(number)) between 1 and 20)
);

create table lot_tantiemes (
    lot_id        uuid not null,
    key_id        uuid not null,
    community_id  uuid not null,
    amount        integer not null,

    primary key (lot_id, key_id),
    foreign key (lot_id, community_id) references lots (id, community_id) on delete cascade,
    foreign key (key_id, community_id) references tantieme_keys (id, community_id),
    constraint lot_tantiemes_positive check (amount > 0)
);

create table lot_ownerships (
    id                   uuid primary key default uuidv7(),
    community_id         uuid not null,
    lot_id               uuid not null,
    owner_membership_id  uuid not null,
    valid_during         tstzrange not null,

    foreign key (lot_id, community_id) references lots (id, community_id),
    foreign key (owner_membership_id, community_id) references memberships (id, community_id),
    constraint lot_ownerships_range_valid
        check (not isempty(valid_during) and lower(valid_during) is not null),
    -- Un lot n'a qu'un propriétaire à un instant donné.
    constraint lot_ownerships_no_overlap
        exclude using gist (lot_id with =, valid_during with &&)
);
