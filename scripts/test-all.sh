#!/usr/bin/env bash
# Runs the whole test suite against the local podman/docker test services (see the README for how they are started).
# Tests whose service variable is unset are skipped, so this also works with only some services running.
export AINTEGRA_TEST_DATABASE_URL=${AINTEGRA_TEST_DATABASE_URL-postgres://aintegra:aintegra@localhost:55432/aintegra}
export AINTEGRA_TEST_REDIS_URL=${AINTEGRA_TEST_REDIS_URL-redis://127.0.0.1:56379}
export AINTEGRA_TEST_AMQP_URL=${AINTEGRA_TEST_AMQP_URL-amqp://guest:guest@127.0.0.1:55672/%2f}
export AINTEGRA_TEST_MONGO_URL=${AINTEGRA_TEST_MONGO_URL-mongodb://127.0.0.1:57017/?directConnection=true}
export AINTEGRA_TEST_KAFKA=${AINTEGRA_TEST_KAFKA-127.0.0.1:59092}
export AINTEGRA_TEST_KAFKA_SASL=${AINTEGRA_TEST_KAFKA_SASL-127.0.0.1:59094}
export AINTEGRA_TEST_MYSQL_URL=${AINTEGRA_TEST_MYSQL_URL-mysql://root:aintegra@127.0.0.1:53306/aintegra}
export AINTEGRA_TEST_LDAP_URL=${AINTEGRA_TEST_LDAP_URL-ldap://127.0.0.1:53389}
export AINTEGRA_TEST_SFTP=${AINTEGRA_TEST_SFTP-127.0.0.1:52222}
export AINTEGRA_TEST_FTP=${AINTEGRA_TEST_FTP-127.0.0.1:52121}
export AINTEGRA_TEST_KAFKA_SCRAM=${AINTEGRA_TEST_KAFKA_SCRAM-127.0.0.1:59095}
export AINTEGRA_TEST_FTPS=${AINTEGRA_TEST_FTPS-127.0.0.1:52221}
export AINTEGRA_TEST_FTPS_CA=${AINTEGRA_TEST_FTPS_CA-/tmp/claude-1000/ftps/c.pem}
export AINTEGRA_TEST_STOMP=${AINTEGRA_TEST_STOMP-127.0.0.1:51613}
export AINTEGRA_TEST_SMTP=${AINTEGRA_TEST_SMTP-127.0.0.1:51025}
export AINTEGRA_TEST_MAILPIT_API=${AINTEGRA_TEST_MAILPIT_API-127.0.0.1:58025}
cd "$(dirname "$0")/.." && exec cargo test --workspace "$@"
