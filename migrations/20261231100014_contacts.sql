-- The community's contact book (0056): the people and organisations it deals
-- with besides its members (partners, providers, a notary…), kept by the CS.
-- The Syndic's contacts are not here: they are memberships with the
-- `syndic` role.
create table contacts (
    id            uuid primary key default uuidv7(),
    community_id  uuid not null references communities (id),
    -- The organisation or professional, e.g. « SOLiHA Paris ».
    name          text not null,
    -- Free text saying what they do for the building, e.g. « Serrurier ».
    role          text not null,
    description   text,
    created_at    timestamptz not null default now(),
    -- Archived contacts leave the book but stay named on past subjects.
    archived_at   timestamptz,

    unique (id, community_id),
    constraint contacts_name_length check (char_length(btrim(name)) between 1 and 200),
    constraint contacts_role_length check (char_length(btrim(role)) between 1 and 120),
    constraint contacts_description_length
        check (description is null or char_length(btrim(description)) between 1 and 2000)
);

create index contacts_by_community on contacts (community_id, name);

-- The people of a contact; their details are professional ones.
create table contact_people (
    id            uuid primary key default uuidv7(),
    contact_id    uuid not null,
    community_id  uuid not null,
    first_name    text not null,
    last_name     text not null,
    job_title     text,
    email         citext,
    phone_numbers text[] not null default '{}',
    created_at    timestamptz not null default now(),

    foreign key (contact_id, community_id) references contacts (id, community_id),
    constraint contact_people_first_name_length check (char_length(btrim(first_name)) between 1 and 100),
    constraint contact_people_last_name_length check (char_length(btrim(last_name)) between 1 and 100),
    constraint contact_people_job_title_length
        check (job_title is null or char_length(btrim(job_title)) between 1 and 100),
    constraint contact_people_phone_numbers_count check (cardinality(phone_numbers) <= 5)
);

create index contact_people_by_contact on contact_people (contact_id);

-- The contacts involved in a subject (« Intervenants »).
create table subject_contacts (
    subject_id              uuid not null,
    contact_id              uuid not null,
    community_id            uuid not null,
    added_by_membership_id  uuid not null,
    added_at                timestamptz not null default now(),

    primary key (subject_id, contact_id),
    foreign key (subject_id, community_id) references subjects (id, community_id),
    foreign key (contact_id, community_id) references contacts (id, community_id),
    foreign key (added_by_membership_id, community_id) references memberships (id, community_id)
);

alter table community_events drop constraint community_events_kind;
alter table community_events add constraint community_events_kind check (kind in (
    'created', 'setting_changed', 'syndic_changed',
    'lot_added', 'lot_removed', 'tantiemes_changed', 'ownership_changed',
    'member_invited', 'member_joined', 'member_declined', 'member_removed',
    'member_return_requested',
    'co_member_added', 'co_member_removed',
    'cs_mandate_started', 'cs_mandate_ended',
    'phone_numbers_changed',
    'account_erased',
    'suspended', 'resumed',
    'owner_details_changed',
    'contact_changed'
));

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
    'decided_outside', 'done_outside',
    'contact_attached', 'contact_detached'
));
