package io.aintegra.camel;

import static org.junit.jupiter.api.Assertions.*;
import static org.junit.jupiter.api.Assumptions.assumeTrue;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.node.ObjectNode;
import org.junit.jupiter.api.Test;

/** Real SQL Server / Oracle servers; skipped unless AINTEGRA_TEST_MSSQL (host:port) / AINTEGRA_TEST_ORACLE (host:port) are set. */
class JdbcServersTest {
    private static JsonNode run(String url, String user, String pass, String sql, String params) throws Exception {
        ObjectNode cfg = Bridge.JSON.createObjectNode().put("url", url).put("username", user).put("password", pass).put("query", sql);
        cfg.set("params", Bridge.JSON.readTree(params));
        return JdbcAgent.execute(cfg).path("body");
    }

    @Test
    void sqlServer() throws Exception {
        String hp = System.getenv("AINTEGRA_TEST_MSSQL");
        assumeTrue(hp != null, "no AINTEGRA_TEST_MSSQL");
        String url = "jdbc:sqlserver://" + hp + ";encrypt=true;trustServerCertificate=true";
        String pw = System.getenv().getOrDefault("AINTEGRA_TEST_MSSQL_PASSWORD", "Aintegra!Pass1");
        run(url, "sa", pw, "IF OBJECT_ID('tempdb..##aint') IS NOT NULL DROP TABLE ##aint; CREATE TABLE ##aint (id int, name nvarchar(20), score float, ok bit)", "[]");
        assertEquals(1, run(url, "sa", pw, "INSERT INTO ##aint VALUES (?, ?, ?, ?)", "[1,\"ana\",1.5,true]").path("rows_affected").asInt());
        JsonNode rows = run(url, "sa", pw, "SELECT id, name, score, ok FROM ##aint WHERE name = ?", "[\"ana\"]");
        assertEquals("ana", rows.get(0).path("name").asText());
        assertEquals(1.5, rows.get(0).path("score").asDouble());
        assertTrue(rows.get(0).path("ok").asBoolean());
        Bridge.BridgeException bad = assertThrows(Bridge.BridgeException.class, () -> run(url, "sa", "wrong", "SELECT 1", "[]"));
        assertEquals("DB_ERROR", bad.code);
        assertFalse(bad.getMessage().contains(url), "the url must not leak into errors");
        assertEquals("DB_ERROR", assertThrows(Bridge.BridgeException.class, () -> run(url, "sa", pw, "SELECT * FROM no_such_table", "[]")).code);
    }

    @Test
    void oracle() throws Exception {
        String hp = System.getenv("AINTEGRA_TEST_ORACLE");
        assumeTrue(hp != null, "no AINTEGRA_TEST_ORACLE");
        String url = "jdbc:oracle:thin:@//" + hp + "/FREEPDB1";
        String pw = System.getenv().getOrDefault("AINTEGRA_TEST_ORACLE_PASSWORD", "Aintegra1");
        try { run(url, "system", pw, "DROP TABLE aint_t", "[]"); } catch (Bridge.BridgeException ignored) { }
        run(url, "system", pw, "CREATE TABLE aint_t (id NUMBER, name VARCHAR2(20), score NUMBER(5,2), created TIMESTAMP)", "[]");
        assertEquals(1, run(url, "system", pw, "INSERT INTO aint_t VALUES (?, ?, ?, SYSTIMESTAMP)", "[1,\"ana\",1.5]").path("rows_affected").asInt());
        JsonNode rows = run(url, "system", pw, "SELECT id, name, score, created FROM aint_t WHERE name = ?", "[\"ana\"]");
        assertEquals("ana", rows.get(0).path("NAME").asText());
        assertEquals(1.5, rows.get(0).path("SCORE").asDouble());
        assertTrue(rows.get(0).path("CREATED").asText().contains("T"), rows.toString());
        run(url, "system", pw, "DROP TABLE aint_t", "[]");
        assertEquals("DB_ERROR", assertThrows(Bridge.BridgeException.class, () -> run(url, "system", pw, "SELECT * FROM no_such_table", "[]")).code);
    }
}
