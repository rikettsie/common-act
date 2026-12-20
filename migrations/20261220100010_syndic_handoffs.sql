create table syndic_handoffs (
    id                       uuid primary key default uuidv7(),
    community_id             uuid not null,
    subject_id               uuid not null unique,
    request_text             text not null,
    handed_by_membership_id  uuid not null,
    handed_at                timestamptz not null default now(),
    acknowledged_at          timestamptz,
    done_at                  timestamptz,

    unique (id, community_id),
    foreign key (subject_id, community_id) references subjects (id, community_id),
    foreign key (handed_by_membership_id, community_id) references memberships (id, community_id),
    constraint syndic_handoffs_request_length
        check (char_length(btrim(request_text)) between 1 and 5000),
    -- « Terminé » implique « accusé » ; les dates sont ordonnées.
    constraint syndic_handoffs_done_implies_ack
        check (done_at is null or acknowledged_at is not null),
    constraint syndic_handoffs_dates_ordered check (
        (acknowledged_at is null or acknowledged_at >= handed_at)
        and (done_at is null or done_at >= acknowledged_at)
    )
);
