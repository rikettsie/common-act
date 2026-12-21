-- The Syndic sees a subject without its members' discussion (plan 0033):
-- each comment belongs to a thread, the members' or the one with the
-- Syndic. Syndic responses recorded by the CS, and comments the Syndic
-- wrote, belong to the Syndic thread.
create type comment_thread as enum ('members', 'syndic');

alter table comments add column thread comment_thread not null default 'members';

update comments set thread = 'syndic'
where kind = 'syndic_response'
   or author_membership_id in (select id from memberships where role = 'syndic');

alter table comments add constraint comments_syndic_response_thread
    check (kind <> 'syndic_response' or thread = 'syndic');

create index comments_by_thread on comments (subject_id, thread, created_at);
