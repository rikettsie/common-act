-- A comment may be only attachments (plan 0036): its text may be empty.
-- The application still requires text from a comment without files.
alter table comments drop constraint comments_body_length;
alter table comments add constraint comments_body_length check (char_length(body) <= 10000);
