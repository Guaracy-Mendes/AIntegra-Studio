package io.aintegra.camel;

import static org.junit.jupiter.api.Assertions.*;

import com.fasterxml.jackson.databind.JsonNode;
import com.sun.net.httpserver.HttpServer;
import java.net.InetSocketAddress;
import java.util.concurrent.atomic.AtomicInteger;
import org.junit.jupiter.api.Test;

class BridgeTest {
    @Test
    void parsesOutputAndErrors() throws Exception {
        AtomicInteger calls = new AtomicInteger();
        HttpServer srv = HttpServer.create(new InetSocketAddress("127.0.0.1", 0), 0);
        srv.createContext("/v1/agents/ok/execute", ex -> {
            calls.incrementAndGet();
            byte[] b = "{\"body\":{\"a\":1}}".getBytes();
            ex.sendResponseHeaders(200, b.length); ex.getResponseBody().write(b); ex.close();
        });
        srv.createContext("/v1/agents/bad/execute", ex -> {
            byte[] b = "{\"error\":{\"code\":\"HTTP_ERROR\",\"message\":\"nope\"}}".getBytes();
            ex.sendResponseHeaders(422, b.length); ex.getResponseBody().write(b); ex.close();
        });
        srv.start();
        try {
            Bridge br = new Bridge("http://127.0.0.1:" + srv.getAddress().getPort(), null);
            JsonNode out = br.execute("ok", Bridge.JSON.readTree("{}"));
            assertEquals(1, out.path("body").path("a").asInt());
            Bridge.BridgeException e = assertThrows(Bridge.BridgeException.class, () -> br.execute("bad", Bridge.JSON.readTree("{}")));
            assertEquals("HTTP_ERROR", e.code);
        } finally { srv.stop(0); }
    }
}
