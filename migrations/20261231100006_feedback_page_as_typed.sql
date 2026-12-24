-- The page a feedback message is about is now typed by its author (0049),
-- pre-filled with the page they came from: free text, not only a path.

alter table feedback_messages drop constraint feedback_messages_from_path;
alter table feedback_messages add constraint feedback_messages_from_path check (
    from_path is null or char_length(btrim(from_path)) between 1 and 200
);
comment on column feedback_messages.from_path is
    'The page or screen the message is about, as its author gave it.';
