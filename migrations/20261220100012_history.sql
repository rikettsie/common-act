create table subject_events (
    id                   bigint generated always as identity primary key,
    community_id         uuid not null,
    subject_id           uuid not null,
    actor_kind           actor_kind not null,
    actor_membership_id  uuid,
    kind                 text not null,
    data                 jsonb not null default '{}',
    created_at           timestamptz not null default now(),

    foreign key (subject_id, community_id) references subjects (id, community_id),
    foreign key (actor_membership_id, community_id) references memberships (id, community_id),
    constraint subject_events_actor check (
        (actor_kind in ('member', 'syndic_link')) = (actor_membership_id is not null)
    ),
    constraint subject_events_kind check (kind in (
        'created', 'edited', 'validated', 'withdrawn',
        'participant_added', 'tag_added', 'tag_removed',
        'poll_opened', 'poll_question_edited', 'poll_deadline_changed', 'poll_closed',
        'cs_motion_opened', 'cs_motion_vote', 'certified', 'not_certified',
        'abandoned', 'handed_to_syndic', 'made_visible_to_syndic',
        'syndic_acknowledged', 'syndic_done', 'syndic_response_recorded',
        'permalink_enabled', 'permalink_revoked', 'attachment_deleted'
    ))
);
create index subject_events_by_subject on subject_events (subject_id, id);

create table community_events (
    id              bigint generated always as identity primary key,
    community_id    uuid not null references communities (id),
    actor_kind      actor_kind not null,
    actor_user_id   uuid references users (id),
    kind            text not null,
    data            jsonb not null default '{}',
    created_at      timestamptz not null default now(),

    constraint community_events_actor check (
        (actor_kind = 'system') = (actor_user_id is null)
    ),
    constraint community_events_kind check (kind in (
        'created', 'setting_changed', 'syndic_changed',
        'lot_added', 'lot_removed', 'tantiemes_changed', 'ownership_changed',
        'member_invited', 'member_joined', 'member_declined', 'member_removed',
        'co_member_added', 'co_member_removed',
        'cs_mandate_started', 'cs_mandate_ended'
    ))
);
create index community_events_by_community on community_events (community_id, id);
