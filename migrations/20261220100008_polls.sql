create table polls (
    id                 uuid primary key default uuidv7(),
    community_id       uuid not null,
    subject_id         uuid not null,
    question           text not null,
    is_anonymous       boolean not null default false,
    status             poll_status not null default 'open',
    opened_at          timestamptz not null default now(),
    deadline           timestamptz not null,
    created_by         uuid not null,
    closed_at          timestamptz,
    certified_at       timestamptz,
    outcome            poll_outcome,
    yes_weight         bigint,
    no_weight          bigint,
    abstain_weight     bigint,
    total_weight       bigint,
    households_voted   integer,
    households_total   integer,

    unique (id, community_id),
    unique (id, subject_id),
    foreign key (subject_id, community_id) references subjects (id, community_id),
    foreign key (created_by, community_id) references memberships (id, community_id),

    constraint polls_question_length check (char_length(btrim(question)) between 1 and 5000),
    constraint polls_deadline_after_opening check (deadline > opened_at),

    -- Un scrutin ouvert n'a ni clôture, ni résultat.
    constraint polls_open_has_no_result check (
        status <> 'open' or (closed_at is null and outcome is null and yes_weight is null)
    ),
    -- Clos (certifié ou non) : date de clôture et résultats complets, figés.
    constraint polls_closed_has_results check (
        status = 'open' or (
            closed_at is not null and outcome is not null
            and yes_weight is not null and no_weight is not null
            and abstain_weight is not null and total_weight is not null
            and households_voted is not null and households_total is not null
        )
    ),
    constraint polls_results_coherent check (
        yes_weight is null or (
            yes_weight >= 0 and no_weight >= 0 and abstain_weight >= 0
            and yes_weight + no_weight + abstain_weight <= total_weight
            and households_voted between 0 and households_total
        )
    ),
    -- Règle de décision de decisions.md : majorité des tantièmes exprimés, égalité = rejet,
    -- aucun vote exprimé = « rejeté, aucun vote ».
    constraint polls_outcome_matches_rule check (
        outcome is null
        or (outcome = 'adopted'           and yes_weight > no_weight)
        or (outcome = 'rejected'          and yes_weight <= no_weight and yes_weight + no_weight > 0)
        or (outcome = 'rejected_no_votes' and yes_weight + no_weight = 0)
    ),
    constraint polls_certified_at check ((status = 'certified') = (certified_at is not null))
);

-- Au plus un scrutin en cours (ouvert ou en attente de certification) par sujet.
create unique index polls_one_active_per_subject
    on polls (subject_id) where status in ('open', 'closed');
create index polls_open_deadline on polls (deadline) where status = 'open';

-- Instantané des foyers votants et de leur poids, pris à l'ouverture du scrutin.
create table poll_electors (
    poll_id              uuid not null,
    owner_membership_id  uuid not null,
    community_id         uuid not null,
    weight               integer not null,

    primary key (poll_id, owner_membership_id),
    foreign key (poll_id, community_id) references polls (id, community_id),
    foreign key (owner_membership_id, community_id) references memberships (id, community_id),
    constraint poll_electors_weight_positive check (weight > 0)
);

-- Vote effectif du foyer : une ligne par foyer, remplacée à chaque nouveau vote.
create table poll_votes (
    poll_id                uuid not null,
    owner_membership_id    uuid not null,
    community_id           uuid not null,
    choice                 vote_choice not null,
    channel                vote_channel not null,
    cast_by_membership_id  uuid not null,
    cast_at                timestamptz not null default now(),

    primary key (poll_id, owner_membership_id),
    -- Seul un foyer de l'instantané peut voter.
    foreign key (poll_id, owner_membership_id) references poll_electors (poll_id, owner_membership_id),
    foreign key (cast_by_membership_id, community_id) references memberships (id, community_id)
);
