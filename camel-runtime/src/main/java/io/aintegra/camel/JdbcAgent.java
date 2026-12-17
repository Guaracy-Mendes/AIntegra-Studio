package io.aintegra.camel;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.node.ArrayNode;
import com.fasterxml.jackson.databind.node.ObjectNode;
import java.io.File;
import java.net.URL;
import java.net.URLClassLoader;
import java.sql.*;
import java.util.ArrayList;
import java.util.Base64;
import java.util.List;
import java.util.Properties;
import java.util.ServiceLoader;

/**
 * {@code db.jdbc} for engines the Rust server has no driver for (Oracle, SQL Server and anything dropped into
 * {@code AINTEGRA_JDBC_DRIVERS}, a directory of driver jars). Config: {@code url} (jdbc:…), {@code query}, {@code params},
 * {@code max_rows}, optional {@code username} / {@code password}. Same output as the Rust agent: rows as objects, or {@code rows_affected}.
 */
public class JdbcAgent {
    /** Engines the server handles itself. */
    static boolean handledByServer(String url) {
        return url.startsWith("jdbc:postgresql:") || url.startsWith("jdbc:mysql:") || url.startsWith("jdbc:mariadb:") || url.startsWith("jdbc:sqlite:");
    }

    private static List<Driver> drivers;
    private static synchronized List<Driver> drivers() throws Exception {
        if (drivers != null) return drivers;
        List<Driver> found = new ArrayList<>();
        ServiceLoader.load(Driver.class).forEach(found::add);
        String dir = System.getenv("AINTEGRA_JDBC_DRIVERS");
        if (dir != null && !dir.isBlank()) {
            File[] jars = new File(dir).listFiles((d, n) -> n.endsWith(".jar"));
            if (jars != null) {
                URL[] urls = new URL[jars.length];
                for (int i = 0; i < jars.length; i++) urls[i] = jars[i].toURI().toURL();
                ServiceLoader.load(Driver.class, new URLClassLoader(urls, JdbcAgent.class.getClassLoader())).forEach(found::add);
            }
        }
        return drivers = found;
    }

    private static Connection connect(String url, String user, String pass) throws Exception {
        Properties p = new Properties();
        if (user != null && !user.isEmpty()) p.setProperty("user", user);
        if (pass != null && !pass.isEmpty()) p.setProperty("password", pass);
        DriverManager.setLoginTimeout(10);
        for (Driver d : drivers()) {
            if (d.acceptsURL(url)) return d.connect(url, p);
        }
        throw new Bridge.BridgeException("CONFIG_ERROR", "no JDBC driver accepts `" + url.split("[?;]")[0] + "`; put the driver jar in AINTEGRA_JDBC_DRIVERS");
    }

    /** Returns an output envelope {@code {"body": …}}. */
    public static JsonNode execute(JsonNode cfg) throws Bridge.BridgeException {
        String url = cfg.path("url").asText(""), sql = cfg.path("query").asText("").trim();
        if (sql.endsWith(";")) sql = sql.substring(0, sql.length() - 1);
        if (url.isEmpty() || sql.isEmpty()) throw new Bridge.BridgeException("CONFIG_ERROR", "`url` and `query` are required");
        int max = cfg.path("max_rows").asInt(10_000);
        try (Connection c = connect(url, cfg.path("username").asText(null), cfg.path("password").asText(null));
             PreparedStatement st = c.prepareStatement(sql)) {
            JsonNode params = cfg.path("params");
            for (int i = 0; i < params.size(); i++) bind(st, i + 1, params.get(i));
            ObjectNode out = Bridge.JSON.createObjectNode();
            if (st.execute()) {
                ArrayNode rows = Bridge.JSON.createArrayNode();
                try (ResultSet rs = st.getResultSet()) {
                    ResultSetMetaData md = rs.getMetaData();
                    while (rs.next() && rows.size() < max) {
                        ObjectNode row = rows.addObject();
                        for (int i = 1; i <= md.getColumnCount(); i++) put(row, md.getColumnLabel(i), rs, i);
                    }
                }
                out.set("body", rows);
            } else {
                out.putObject("body").put("rows_affected", st.getUpdateCount());
            }
            return out;
        } catch (Bridge.BridgeException e) {
            throw e;
        } catch (SQLTransientException | SQLRecoverableException e) {
            throw new Bridge.BridgeException("DB_CONNECT", e.getMessage());
        } catch (SQLException e) {
            // connection failures have a SQLState starting with 08
            boolean conn = e.getSQLState() != null && e.getSQLState().startsWith("08");
            throw new Bridge.BridgeException(conn ? "DB_CONNECT" : "DB_ERROR", e.getMessage().replace(url, "<url>"));
        } catch (Exception e) {
            throw new Bridge.BridgeException("DB_ERROR", String.valueOf(e.getMessage()));
        }
    }

    private static void bind(PreparedStatement st, int i, JsonNode v) throws SQLException {
        if (v.isNull() || v.isMissingNode()) st.setNull(i, Types.NULL);
        else if (v.isBoolean()) st.setBoolean(i, v.asBoolean());
        else if (v.isIntegralNumber()) st.setLong(i, v.asLong());
        else if (v.isNumber()) st.setDouble(i, v.asDouble());
        else if (v.isTextual()) st.setString(i, v.asText());
        else st.setString(i, v.toString());
    }

    private static void put(ObjectNode row, String name, ResultSet rs, int i) throws SQLException {
        Object o = rs.getObject(i);
        if (o == null) row.putNull(name);
        else if (o instanceof Boolean b) row.put(name, b);
        else if (o instanceof Integer n) row.put(name, n);
        else if (o instanceof Long n) row.put(name, n);
        else if (o instanceof Short n) row.put(name, (int) n);
        else if (o instanceof Float n) row.put(name, n);
        else if (o instanceof Double n) row.put(name, n);
        else if (o instanceof java.math.BigDecimal n) row.put(name, n);
        else if (o instanceof java.math.BigInteger n) row.put(name, n.toString());
        else if (o instanceof byte[] b) row.put(name, Base64.getEncoder().encodeToString(b));
        else if (o instanceof Blob b) row.put(name, Base64.getEncoder().encodeToString(b.getBytes(1, (int) b.length())));
        else if (o instanceof Clob cl) row.put(name, cl.getSubString(1, (int) cl.length()));
        else if (o instanceof Timestamp t) row.put(name, t.toInstant().toString());
        else row.put(name, o.toString());
    }
}
