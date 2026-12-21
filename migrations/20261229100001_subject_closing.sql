-- Closing and reopening a subject (plan 0031): an optional note, and the
-- 'closed' status in the rules on subjects and their history.

alter table subjects add column closing_note text;
alter table subjects add constraint subjects_closing_note check (
    closing_note is null
    or (status = 'closed' and char_length(btrim(closing_note)) between 1 and 500)
);

-- A subject is closed only once open, so it has its opening.
alter table subjects drop constraint subjects_opened_by_status;
alter table subjects add constraint subjects_opened_by_status check (
    (status in ('pending', 'withdrawn') and opened_at is null)
    or (status in ('open', 'closed', 'decided', 'handed_to_syndic', 'acknowledged', 'done')
        and opened_at is not null)
    or status = 'abandoned'   -- un sujet peut être abandonné avant ou après ouverture
);

alter table subjects drop constraint subjects_closed_at_consistency;
alter table subjects add constraint subjects_closed_at_consistency check (
    (status in ('closed', 'decided', 'handed_to_syndic', 'acknowledged', 'done',
                'abandoned', 'withdrawn'))
    = (closed_at is not null)
);

alter table subjects drop constraint subjects_private_never_decided;
alter table subjects add constraint subjects_private_never_decided check (
    visibility = 'public' or status in ('pending', 'open', 'closed', 'abandoned', 'withdrawn')
);

create or replace function subjects_status_transition() returns trigger
language plpgsql as $$
begin
    if not (
        (old.status = 'pending' and new.status in ('open', 'withdrawn', 'abandoned'))
        or (old.status = 'open' and new.status in ('closed', 'decided', 'abandoned'))
        or (old.status = 'closed' and new.status = 'open')
        or (old.status = 'decided' and new.status = 'handed_to_syndic')
        or (old.status = 'handed_to_syndic' and new.status in ('acknowledged', 'done'))
        or (old.status = 'acknowledged' and new.status = 'done')
    ) then
        perform raise_invariant('subjects_status_transition',
            format('a subject cannot go from %s to %s', old.status, new.status));
    end if;
    return new;
end;
$$;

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
    'comment_hidden'
));
