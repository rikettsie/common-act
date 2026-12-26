-- The instance's technical providers (0048), named in the privacy notices:
-- set with the publisher, one line each, instead of written in templates.

alter table platform_publisher add column processors text[] not null default '{}';
alter table platform_publisher add constraint platform_publisher_processors check (
    cardinality(processors) <= 10
);
