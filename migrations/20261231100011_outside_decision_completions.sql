-- A decision taken outside the application, carried out without the
-- Syndic (0053, follow-up): when, and who recorded it.
create table outside_decision_completions (
    subject_id                uuid primary key references outside_decisions (subject_id),
    community_id              uuid not null references communities (id),
    done_on                   date not null,
    recorded_by_membership_id uuid not null,
    recorded_at               timestamptz not null default now(),

    foreign key (recorded_by_membership_id, community_id) references memberships (id, community_id)
);

revoke update, delete, truncate on outside_decision_completions from common_act_app;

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
    'decided_outside', 'done_outside'
));
