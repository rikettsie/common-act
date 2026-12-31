-- Whether every member sees the lots, their tantièmes and their owners'
-- names (0055); the CS turns it on, after telling the co-owners.
alter table communities add column lots_visible_to_members boolean not null default false;
