-- Cross-row invariants that CHECK and foreign keys cannot express (schema.md §5).
-- Every violation raises check_violation (23514) with a named constraint, so the
-- application can recognise it like any other constraint violation.

create function raise_invariant(constraint_name text, message text) returns void
language plpgsql as $$
begin
    raise exception '%', message
        using errcode = 'check_violation', constraint = constraint_name;
end;
$$;

-- T1: a subject's visibility never changes.
create function subjects_visibility_immutable() returns trigger
language plpgsql as $$
begin
    perform raise_invariant('subjects_visibility_immutable',
        'the visibility of a subject cannot change');
    return new;
end;
$$;

create trigger t1_subjects_visibility_immutable
    before update of visibility on subjects
    for each row when (old.visibility is distinct from new.visibility)
    execute function subjects_visibility_immutable();

-- T2: only the lifecycle transitions of decisions.md are allowed.
create function subjects_status_transition() returns trigger
language plpgsql as $$
begin
    if not (
        (old.status = 'pending' and new.status in ('open', 'withdrawn', 'abandoned'))
        or (old.status = 'open' and new.status in ('decided', 'abandoned'))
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

create trigger t2_subjects_status_transition
    before update of status on subjects
    for each row when (old.status is distinct from new.status)
    execute function subjects_status_transition();

-- T3: the proposal text is locked once a vote exists.
create function polls_question_locked() returns trigger
language plpgsql as $$
begin
    if exists (select 1 from poll_votes where poll_id = old.id) then
        perform raise_invariant('polls_question_locked',
            'the proposal text cannot change once votes have been cast');
    end if;
    return new;
end;
$$;

create trigger t3_polls_question_locked
    before update of question on polls
    for each row when (old.question is distinct from new.question)
    execute function polls_question_locked();

-- T4: a poll is opened only on a public, open subject.
create function polls_subject_public_and_open() returns trigger
language plpgsql as $$
declare
    subject_visibility subject_visibility;
    subject_status subject_status;
begin
    select visibility, status into subject_visibility, subject_status
    from subjects where id = new.subject_id
    for share;

    if subject_visibility <> 'public' or subject_status <> 'open' then
        perform raise_invariant('polls_subject_public_and_open',
            'a poll can only be opened on a public, open subject');
    end if;
    return new;
end;
$$;

create trigger t4_polls_subject_public_and_open
    before insert on polls
    for each row execute function polls_subject_public_and_open();

-- T5: votes are accepted only on an open poll before its deadline, and only
-- from the household's owner or its active co-member.
create function poll_votes_allowed() returns trigger
language plpgsql as $$
declare
    poll_status poll_status;
    poll_deadline timestamptz;
begin
    select status, deadline into poll_status, poll_deadline
    from polls where id = new.poll_id
    for share;

    if poll_status <> 'open' or now() >= poll_deadline then
        perform raise_invariant('poll_votes_poll_open',
            'votes are only accepted on an open poll before its deadline');
    end if;

    if new.cast_by_membership_id <> new.owner_membership_id and not exists (
        select 1 from memberships
        where id = new.cast_by_membership_id
          and role = 'co_member'
          and status = 'active'
          and owner_membership_id = new.owner_membership_id
    ) then
        perform raise_invariant('poll_votes_cast_by_household',
            'a vote can only be cast by the owner or their active co-member');
    end if;
    return new;
end;
$$;

create trigger t5_poll_votes_allowed
    before insert or update on poll_votes
    for each row execute function poll_votes_allowed();

-- T6: a co-member is attached to an owner, and an owner with co-members keeps
-- the owner role.
create function memberships_owner_link() returns trigger
language plpgsql as $$
begin
    if new.owner_membership_id is not null and not exists (
        select 1 from memberships where id = new.owner_membership_id and role = 'owner'
    ) then
        perform raise_invariant('memberships_co_member_of_owner',
            'a co-member must be attached to an owner');
    end if;

    if tg_op = 'UPDATE' and old.role = 'owner' and new.role <> 'owner' and exists (
        select 1 from memberships where owner_membership_id = old.id
    ) then
        perform raise_invariant('memberships_co_member_of_owner',
            'an owner with a co-member cannot change role');
    end if;
    return new;
end;
$$;

create trigger t6_memberships_owner_link
    before insert or update of role, owner_membership_id on memberships
    for each row execute function memberships_owner_link();

-- T7: a CS mandate belongs to an active owner or co-member, and an owner and
-- their co-member never both hold an active mandate (the owner gave up their
-- candidacy in favour of their spouse or partner, art. 21 of the law of 1965).
create function cs_mandates_eligible() returns trigger
language plpgsql as $$
declare
    member_role membership_role;
    member_status membership_status;
    member_owner uuid;
begin
    select role, status, owner_membership_id into member_role, member_status, member_owner
    from memberships where id = new.membership_id
    for share;

    if member_role not in ('owner', 'co_member') or member_status <> 'active' then
        perform raise_invariant('cs_mandates_eligible_member',
            'a CS mandate requires an active owner or co-member');
    end if;

    if new.ended_on is null and exists (
        select 1
        from cs_mandates m
        join memberships other on other.id = m.membership_id
        where m.ended_on is null
          and m.id <> new.id
          and (
              (member_role = 'co_member' and other.id = member_owner)
              or (member_role = 'owner' and other.owner_membership_id = new.membership_id)
          )
    ) then
        perform raise_invariant('cs_mandates_one_per_household',
            'an owner and their co-member cannot both hold an active CS mandate');
    end if;
    return new;
end;
$$;

create trigger t7_cs_mandates_eligible
    before insert or update on cs_mandates
    for each row execute function cs_mandates_eligible();

-- T8: only current CS members vote, only on pending motions, and a vote is final.
create function cs_motion_votes_allowed() returns trigger
language plpgsql as $$
begin
    if tg_op in ('UPDATE', 'DELETE') then
        perform raise_invariant('cs_motion_votes_final', 'a CS vote on a motion is final');
    end if;

    if not exists (
        select 1 from cs_motions where id = new.motion_id and status = 'pending'
    ) then
        perform raise_invariant('cs_motion_votes_motion_pending',
            'votes are only accepted on a pending motion');
    end if;

    if not exists (
        select 1 from cs_mandates
        where membership_id = new.membership_id and ended_on is null
    ) then
        perform raise_invariant('cs_motion_votes_cs_member',
            'only current CS members can vote on a motion');
    end if;
    return new;
end;
$$;

create trigger t8_cs_motion_votes_allowed
    before insert or update or delete on cs_motion_votes
    for each row execute function cs_motion_votes_allowed();

-- T9: participants are added only to private subjects, and are owners or co-members.
create function subject_participants_allowed() returns trigger
language plpgsql as $$
begin
    if not exists (
        select 1 from subjects where id = new.subject_id and visibility = 'private'
    ) then
        perform raise_invariant('subject_participants_private_subject',
            'participants can only be added to a private subject');
    end if;

    if not exists (
        select 1 from memberships
        where id = new.membership_id and role in ('owner', 'co_member')
    ) then
        perform raise_invariant('subject_participants_member_role',
            'only owners and co-members can take part in a private subject');
    end if;
    return new;
end;
$$;

create trigger t9_subject_participants_allowed
    before insert or update on subject_participants
    for each row execute function subject_participants_allowed();

-- T10: at most 10 live files per comment.
create function stored_files_per_comment_limit() returns trigger
language plpgsql as $$
begin
    -- Lock the comment so concurrent uploads are counted one at a time.
    perform 1 from comments where id = new.comment_id for update;

    if (
        select count(*) from stored_files
        where comment_id = new.comment_id and deleted_at is null and id <> new.id
    ) >= 10 then
        perform raise_invariant('stored_files_per_comment_limit',
            'a comment can carry at most 10 files');
    end if;
    return new;
end;
$$;

create trigger t10_stored_files_per_comment_limit
    before insert or update of comment_id, deleted_at on stored_files
    for each row when (new.comment_id is not null and new.deleted_at is null)
    execute function stored_files_per_comment_limit();

-- T11: a lot is owned by an owner membership.
create function lot_ownerships_owner_role() returns trigger
language plpgsql as $$
begin
    if not exists (
        select 1 from memberships where id = new.owner_membership_id and role = 'owner'
    ) then
        perform raise_invariant('lot_ownerships_owner_role',
            'a lot can only be owned by an owner membership');
    end if;
    return new;
end;
$$;

create trigger t11_lot_ownerships_owner_role
    before insert or update of owner_membership_id on lot_ownerships
    for each row execute function lot_ownerships_owner_role();

-- T12: a subject's Syndic statuses and its handoff dates agree. Checked at
-- commit time, so the subject and its handoff can be updated in any order
-- within one transaction.
create function syndic_handoff_consistency(checked_subject_id uuid) returns void
language plpgsql as $$
declare
    current_status subject_status;
    handoff syndic_handoffs%rowtype;
    has_handoff boolean;
begin
    select status into current_status from subjects where id = checked_subject_id;
    select * into handoff from syndic_handoffs where subject_id = checked_subject_id;
    has_handoff := found;

    if current_status in ('handed_to_syndic', 'acknowledged', 'done') then
        if not has_handoff then
            perform raise_invariant('syndic_handoffs_status_consistency',
                'a subject handed to the Syndic must have a handoff');
        end if;
        if not (
            (current_status = 'handed_to_syndic'
                and handoff.acknowledged_at is null and handoff.done_at is null)
            or (current_status = 'acknowledged'
                and handoff.acknowledged_at is not null and handoff.done_at is null)
            or (current_status = 'done' and handoff.done_at is not null)
        ) then
            perform raise_invariant('syndic_handoffs_status_consistency',
                'the handoff dates do not match the subject status');
        end if;
    elsif has_handoff then
        perform raise_invariant('syndic_handoffs_status_consistency',
            'only a subject handed to the Syndic can have a handoff');
    end if;
end;
$$;

create function subjects_check_syndic_handoff() returns trigger
language plpgsql as $$
begin
    perform syndic_handoff_consistency(new.id);
    return null;
end;
$$;

create function syndic_handoffs_check_subject() returns trigger
language plpgsql as $$
begin
    if tg_op = 'DELETE' then
        perform syndic_handoff_consistency(old.subject_id);
    else
        perform syndic_handoff_consistency(new.subject_id);
    end if;
    return null;
end;
$$;

create constraint trigger t12_subjects_syndic_handoff
    after insert or update of status on subjects
    deferrable initially deferred
    for each row execute function subjects_check_syndic_handoff();

create constraint trigger t12_syndic_handoffs_subject
    after insert or update or delete on syndic_handoffs
    deferrable initially deferred
    for each row execute function syndic_handoffs_check_subject();

-- T13: history tables are append-only.
create function history_append_only() returns trigger
language plpgsql as $$
begin
    perform raise_invariant('history_append_only', 'history rows cannot be changed or deleted');
    return null;
end;
$$;

create trigger t13_subject_events_append_only
    before update or delete on subject_events
    for each row execute function history_append_only();

create trigger t13_subject_events_no_truncate
    before truncate on subject_events
    for each statement execute function history_append_only();

create trigger t13_community_events_append_only
    before update or delete on community_events
    for each row execute function history_append_only();

create trigger t13_community_events_no_truncate
    before truncate on community_events
    for each statement execute function history_append_only();

-- T14: subjects.updated_at follows every change.
create function subjects_touch_updated_at() returns trigger
language plpgsql as $$
begin
    new.updated_at := now();
    return new;
end;
$$;

create trigger t14_subjects_touch_updated_at
    before update on subjects
    for each row execute function subjects_touch_updated_at();
