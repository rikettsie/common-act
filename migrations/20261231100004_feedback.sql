-- Feedback to the Common Act team (0045): a problem, an idea, anything
-- else. Kept one year; the author link goes when their account is erased.

create table feedback_messages (
    id             uuid primary key default uuidv7(),
    community_id   uuid not null references communities (id),
    -- Null once the author's account is erased (0038): the text stays.
    membership_id  uuid references memberships (id),
    kind           text not null,
    body           text not null,
    -- The page it was sent from, path only.
    from_path      text,
    created_at     timestamptz not null default now(),

    constraint feedback_messages_kind check (kind in ('problem', 'idea', 'other')),
    constraint feedback_messages_body check (char_length(btrim(body)) between 10 and 2000),
    constraint feedback_messages_from_path check (
        from_path is null or (from_path like '/%' and char_length(from_path) <= 300)
    )
);
create index feedback_messages_author on feedback_messages (membership_id, created_at);
create index feedback_messages_created on feedback_messages (created_at);
