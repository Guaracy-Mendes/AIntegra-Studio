package io.aintegra.camel;

import static org.junit.jupiter.api.Assertions.*;

import com.fasterxml.jackson.databind.JsonNode;
import org.junit.jupiter.api.Test;

class JdbcAgentTest {
    private JsonNode run(String sql, String params) throws Exception {
        var cfg = Bridge.JSON.createObjectNode().put("url", "jdbc:h2:mem:t1;DB_CLOSE_DELAY=-1").put("query", sql);
        cfg.set("params", Bridge.JSON.readTree(params));
        return JdbcAgent.execute(cfg).path("body");
    }

    @Test
    void roundTripsRowsAndParameters() throws Exception {
        run("create table if not exists t (id int primary key, name varchar(20), score double, ok boolean)", "[]");
        assertEquals(1, run("insert into t values (?, ?, ?, ?)", "[1,\"ana\",1.5,true]").path("rows_affected").asInt());
        run("insert into t values (?, ?, ?, ?)", "[2,\"bob\",null,false]");
        JsonNode rows = run("select id, name, score, ok from t order by id", "[]");
        assertEquals("ana", rows.get(0).path("NAME").asText());
        assertEquals(1.5, rows.get(0).path("SCORE").asDouble());
        assertTrue(rows.get(0).path("OK").asBoolean());
        assertTrue(rows.get(1).path("SCORE").isNull());
        assertEquals(1, run("select count(*) as n from t where name = ?", "[\"bob\"]").get(0).path("N").asInt());
    }

    @Test
    void reportsErrorsWithCodes() {
        Bridge.BridgeException e = assertThrows(Bridge.BridgeException.class, () -> run("select * from missing_table", "[]"));
        assertEquals("DB_ERROR", e.code);
        Bridge.BridgeException none = assertThrows(Bridge.BridgeException.class, () -> JdbcAgent.execute(Bridge.JSON.readTree("{\"url\":\"jdbc:nosuch:x\",\"query\":\"select 1\"}")));
        assertEquals("CONFIG_ERROR", none.code);
    }

    @Test
    void decidesWhoRunsTheEngine() {
        assertTrue(JdbcAgent.handledByServer("jdbc:postgresql://h/d"));
        assertFalse(JdbcAgent.handledByServer("jdbc:oracle:thin:@h:1521/x"));
        assertFalse(JdbcAgent.handledByServer("jdbc:sqlserver://h;databaseName=d"));
    }
}
