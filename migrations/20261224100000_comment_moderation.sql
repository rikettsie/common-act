-- CS moderation (0020): a CS member hides another member's comment, with
-- a reason shown in its place. Distinct from deletion by its author
-- (deleted_at). Expand only: new nullable columns, one more event kind.
alter table comments
    add column hidden_at               timestamptz,
    add column hidden_by_membership_id uuid,
    add column hidden_reason           text;

alter table comments
    add constraint comments_hidden_by_same_community
        foreign key (hidden_by_membership_id, community_id)
        references memberships (id, community_id),
    add constraint comments_hidden_complete check (
        (hidden_at is null) = (hidden_by_membership_id is null)
        and (hidden_at is null) = (hidden_reason is null)
    ),
    add constraint comments_hidden_reason_length
        check (char_length(btrim(hidden_reason)) between 1 and 500);

alter table subject_events drop constraint subject_events_kind;
alter table subject_events add constraint subject_events_kind check (kind in (
    'created', 'edited', 'validated', 'withdrawn',
    'participant_added', 'tag_added', 'tag_removed',
    'poll_opened', 'poll_question_edited', 'poll_deadline_changed', 'poll_closed',
    'cs_motion_opened', 'cs_motion_vote', 'certified', 'not_certified',
    'abandoned', 'handed_to_syndic', 'made_visible_to_syndic',
    'syndic_acknowledged', 'syndic_done', 'syndic_response_recorded',
    'permalink_enabled', 'permalink_revoked', 'attachment_deleted',
    'comment_hidden'
));
