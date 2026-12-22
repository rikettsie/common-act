-- GDPR features (plan 0038).

-- An account erased, at the person's request, by the platform admin, or
-- three months after its owner's last lot was sold.
alter table community_events drop constraint community_events_kind;
alter table community_events add constraint community_events_kind check (kind in (
    'created', 'setting_changed', 'syndic_changed',
    'lot_added', 'lot_removed', 'tantiemes_changed', 'ownership_changed',
    'member_invited', 'member_joined', 'member_declined', 'member_removed',
    'member_return_requested',
    'co_member_added', 'co_member_removed',
    'cs_mandate_started', 'cs_mandate_ended',
    'phone_numbers_changed',
    'account_erased'
));

-- History stays append-only, with one exception: purge_abandoned_subject
-- deletes the history of the subject it purges, two years after it was
-- abandoned (retention). That function runs as the schema owner; the
-- application role has no right to delete history rows anyway.
create or replace function history_append_only() returns trigger
language plpgsql as $$
begin
    if tg_op = 'DELETE' and tg_table_name = 'subject_events' then
        if old.subject_id::text = current_setting('common_act.purging_subject', true) then
            return old;
        end if;
    end if;
    perform raise_invariant('history_append_only', 'history rows cannot be changed or deleted');
    return null;
end;
$$;

-- A CS vote is final, except when its subject is purged.
create or replace function cs_motion_votes_allowed() returns trigger
language plpgsql as $$
begin
    if tg_op = 'DELETE' then
        if exists (select 1 from cs_motions m
                   where m.id = old.motion_id
                     and m.subject_id::text = current_setting('common_act.purging_subject', true))
        then
            return old;
        end if;
    end if;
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

-- Deletes an abandoned subject and everything hanging from it: polls and
-- their votes, CS motions, comments, attachment rows, tags, participants
-- and history. Returns the storage keys of its files, for the application
-- to remove from storage once the transaction commits.
create function purge_abandoned_subject(p_subject uuid) returns setof text
language plpgsql security definer set search_path = public as $$
declare
    keys text[];
begin
    if not exists (select 1 from subjects where id = p_subject and status = 'abandoned') then
        perform raise_invariant('purge_abandoned_only', 'only an abandoned subject is purged');
    end if;
    perform set_config('common_act.purging_subject', p_subject::text, true);
    select coalesce(array_agg(storage_key), '{}') into keys
    from stored_files where subject_id = p_subject;

    delete from tokens where poll_id in (select id from polls where subject_id = p_subject);
    delete from tokens
    where handoff_id in (select id from syndic_handoffs where subject_id = p_subject);
    delete from cs_motion_votes
    where motion_id in (select id from cs_motions where subject_id = p_subject);
    delete from cs_motions where subject_id = p_subject;
    delete from poll_votes where poll_id in (select id from polls where subject_id = p_subject);
    delete from poll_electors where poll_id in (select id from polls where subject_id = p_subject);
    delete from polls where subject_id = p_subject;
    delete from stored_files where subject_id = p_subject;
    delete from comments where subject_id = p_subject;
    delete from subject_tags where subject_id = p_subject;
    delete from subject_participants where subject_id = p_subject;
    delete from syndic_handoffs where subject_id = p_subject;
    delete from subject_events where subject_id = p_subject;
    delete from subjects where id = p_subject;

    perform set_config('common_act.purging_subject', '', true);
    return query select unnest(keys);
end;
$$;

revoke all on function purge_abandoned_subject(uuid) from public;
grant execute on function purge_abandoned_subject(uuid) to common_act_app;
