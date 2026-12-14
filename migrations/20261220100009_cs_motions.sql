create table cs_motions (
    id                uuid primary key default uuidv7(),
    community_id      uuid not null,
    subject_id        uuid not null,
    poll_id           uuid,
    kind              cs_motion_kind not null,
    status            cs_motion_status not null default 'pending',
    cs_size           smallint not null,
    majority_required smallint not null,
    proposal_reason   text,
    created_by        uuid,             -- null : créée par le système (clôture d'un scrutin)
    created_at        timestamptz not null default now(),
    deadline          timestamptz not null,
    resolved_at       timestamptz,

    unique (id, community_id),
    foreign key (subject_id, community_id) references subjects (id, community_id),
    foreign key (poll_id, subject_id) references polls (id, subject_id),
    foreign key (created_by, community_id) references memberships (id, community_id),

    constraint cs_motions_kind_target check (
        (kind = 'poll_certification' and poll_id is not null)
        or (kind = 'subject_abandonment' and poll_id is null and created_by is not null
            and proposal_reason is not null
            and char_length(btrim(proposal_reason)) between 1 and 2000)
    ),
    -- Majorité = plus de la moitié des membres du CS au moment de la motion (3 sur 5).
    constraint cs_motions_majority check (cs_size >= 1 and majority_required = cs_size / 2 + 1),
    constraint cs_motions_deadline check (deadline > created_at),
    constraint cs_motions_resolution check ((status = 'pending') = (resolved_at is null))
);

-- Une seule motion en cours par sujet.
create unique index cs_motions_one_pending_per_subject
    on cs_motions (subject_id) where status = 'pending';
create index cs_motions_pending_deadline on cs_motions (deadline) where status = 'pending';

create table cs_motion_votes (
    motion_id      uuid not null,
    membership_id  uuid not null,
    community_id   uuid not null,
    approve        boolean not null,
    reason         text,
    cast_at        timestamptz not null default now(),

    primary key (motion_id, membership_id),
    foreign key (motion_id, community_id) references cs_motions (id, community_id),
    foreign key (membership_id, community_id) references memberships (id, community_id),
    -- Refuser de certifier (ou s'opposer à un abandon) exige un motif.
    constraint cs_motion_votes_reason_when_rejecting check (
        approve or (reason is not null and char_length(btrim(reason)) between 1 and 2000)
    )
);
