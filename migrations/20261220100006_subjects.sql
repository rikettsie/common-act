create table subjects (
    id                       uuid primary key default uuidv7(),
    community_id             uuid not null references communities (id),
    author_membership_id     uuid not null,
    title                    text not null,
    description              text not null,
    visibility               subject_visibility not null,
    status                   subject_status not null default 'pending',
    decision_outcome         decision_outcome,
    created_at               timestamptz not null default now(),
    updated_at               timestamptz not null default now(),
    opened_at                timestamptz,
    opened_by_membership_id  uuid,
    closed_at                timestamptz,
    abandon_reason           text,
    syndic_visible_at        timestamptz,
    permalink_token          uuid unique,
    search_vector            tsvector generated always as (
        to_tsvector('fr_unaccent', title || ' ' || description)
    ) stored,

    unique (id, community_id),
    foreign key (author_membership_id, community_id) references memberships (id, community_id),
    foreign key (opened_by_membership_id, community_id) references memberships (id, community_id),

    constraint subjects_title_length check (char_length(btrim(title)) between 1 and 200),
    constraint subjects_description_length check (char_length(description) <= 20000),

    -- Validation : ni date ni validateur avant l'ouverture ; les deux après.
    constraint subjects_opened_consistency
        check ((opened_at is null) = (opened_by_membership_id is null)),
    constraint subjects_opened_by_status check (
        (status in ('pending', 'withdrawn') and opened_at is null)
        or (status in ('open', 'decided', 'handed_to_syndic', 'acknowledged', 'done')
            and opened_at is not null)
        or status = 'abandoned'   -- un sujet peut être abandonné avant ou après ouverture
    ),

    -- Une issue existe exactement pour les sujets décidés et leurs suites.
    constraint subjects_outcome_when_decided check (
        (status in ('decided', 'handed_to_syndic', 'acknowledged', 'done'))
        = (decision_outcome is not null)
    ),
    -- Seule une proposition adoptée est transmise au Syndic.
    constraint subjects_only_adopted_handed check (
        status not in ('handed_to_syndic', 'acknowledged', 'done')
        or decision_outcome = 'adopted'
    ),

    -- Date de clôture : posée à la décision, à l'abandon ou au retrait.
    constraint subjects_closed_at_consistency check (
        (status in ('decided', 'handed_to_syndic', 'acknowledged', 'done',
                    'abandoned', 'withdrawn'))
        = (closed_at is not null)
    ),
    constraint subjects_abandon_reason check (
        ((status = 'abandoned') = (abandon_reason is not null))
        and (abandon_reason is null or char_length(btrim(abandon_reason)) between 1 and 2000)
    ),

    -- Pas de scrutin dans un sujet privé, donc jamais décidé ni transmis.
    constraint subjects_private_never_decided check (
        visibility = 'public' or status in ('pending', 'open', 'abandoned', 'withdrawn')
    ),
    -- Permalien et visibilité Syndic : sujets publics uniquement.
    constraint subjects_permalink_public_only
        check (permalink_token is null or visibility = 'public'),
    constraint subjects_syndic_visible_public_only
        check (syndic_visible_at is null or visibility = 'public'),
    -- Un sujet transmis est forcément visible du Syndic.
    constraint subjects_handed_is_visible check (
        status not in ('handed_to_syndic', 'acknowledged', 'done')
        or syndic_visible_at is not null
    )
);

create index subjects_list on subjects (community_id, status, created_at desc);
create index subjects_closed on subjects (community_id, closed_at desc) where closed_at is not null;
create index subjects_search on subjects using gin (search_vector);

create table subject_participants (
    subject_id     uuid not null,
    membership_id  uuid not null,
    community_id   uuid not null,
    added_by       uuid not null,
    added_at       timestamptz not null default now(),

    primary key (subject_id, membership_id),
    foreign key (subject_id, community_id) references subjects (id, community_id),
    foreign key (membership_id, community_id) references memberships (id, community_id),
    foreign key (added_by, community_id) references memberships (id, community_id)
);

create table tags (
    id            uuid primary key default uuidv7(),
    community_id  uuid not null references communities (id),
    name          citext not null,

    unique (community_id, name),
    unique (id, community_id),
    constraint tags_name_length check (char_length(btrim(name)) between 1 and 40)
);

create table subject_tags (
    subject_id    uuid not null,
    tag_id        uuid not null,
    community_id  uuid not null,

    primary key (subject_id, tag_id),
    foreign key (subject_id, community_id) references subjects (id, community_id) on delete cascade,
    foreign key (tag_id, community_id) references tags (id, community_id) on delete cascade
);
create index subject_tags_by_tag on subject_tags (tag_id);
