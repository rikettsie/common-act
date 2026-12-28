-- Decisions taken outside the application (0053): a general assembly, an
-- agreement signed between private parties, a contract. The subject is
-- decided without a poll; this row says when, and on what basis.
create table outside_decisions (
    subject_id                uuid primary key,
    community_id              uuid not null references communities (id),
    decided_on                date not null,
    source                    text not null,
    recorded_by_membership_id uuid not null,
    recorded_at               timestamptz not null default now(),

    foreign key (subject_id, community_id) references subjects (id, community_id),
    foreign key (recorded_by_membership_id, community_id) references memberships (id, community_id),
    constraint outside_decisions_source_length check (char_length(btrim(source)) between 1 and 200),
    constraint outside_decisions_not_before_1900 check (decided_on >= date '1900-01-01')
);

-- A fact recorded once: never changed or deleted by the application.
revoke update, delete, truncate on outside_decisions from common_act_app;

alter table subject_events drop constraint subject_events_kind;
alter table subject_events add constraint subject_events_kind check (kind in (
    'created', 'edited', 'validated', 'withdrawn',
    'participant_added', 'tag_added', 'tag_removed',
    'poll_opened', 'poll_question_edited', 'poll_deadline_changed', 'poll_closed',
    'cs_motion_opened', 'cs_motion_vote', 'certified', 'not_certified',
    'closed', 'reopened',
    'abandoned', 'handed_to_syndic', 'made_visible_to_syndic',
    'syndic_acknowledged', 'syndic_done', 'syndic_response_recorded',
    'permalink_enabled', 'permalink_revoked', 'attachment_deleted',
    'comment_hidden',
    'decided_outside'
));
