package io.aintegra.camel;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.time.Duration;

/** Client of the Rust server's `POST /v1/agents/{type}/execute`. */
public class Bridge {
    static final ObjectMapper JSON = new ObjectMapper();
    private final HttpClient http = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).build();
    private final String base;
    private final String token;

    private GrpcBridge grpc;

    /** Uses gRPC instead of HTTP for agent calls. */
    public Bridge viaGrpc(String target) { this.grpc = new GrpcBridge(target, token); return this; }

    public Bridge(String base, String token) { this.base = base.replaceAll("/+$", ""); this.token = token; }

    public static Bridge fromEnv() {
        String url = System.getenv().getOrDefault("AINTEGRA_URL", "http://127.0.0.1:8080");
        Bridge b = new Bridge(url, System.getenv("AINTEGRA_API_TOKEN"));
        String g = System.getenv("AINTEGRA_GRPC_URL"); // host:port of the server's AINTEGRA_GRPC_ADDR
        return g == null || g.isEmpty() ? b : b.viaGrpc(g);
    }

    /** Returns the output envelope, or throws with the agent's error code and message. */
    public JsonNode execute(String agentType, JsonNode request) throws Exception { return execute(agentType, request, 120_000); }

    public JsonNode execute(String agentType, JsonNode request, long timeoutMs) throws Exception {
        if (grpc != null) return grpc.execute(agentType, request, timeoutMs);
        HttpRequest.Builder b = HttpRequest.newBuilder(URI.create(base + "/v1/agents/" + agentType + "/execute"))
            .timeout(Duration.ofMillis(timeoutMs)).header("content-type", "application/json")
            .POST(HttpRequest.BodyPublishers.ofString(JSON.writeValueAsString(request)));
        if (token != null && !token.isEmpty()) b.header("authorization", "Bearer " + token);
        HttpResponse<String> r = http.send(b.build(), HttpResponse.BodyHandlers.ofString());
        JsonNode body = JSON.readTree(r.body());
        if (r.statusCode() >= 300) {
            JsonNode err = body.path("error");
            throw new BridgeException(err.path("code").asText("BRIDGE_ERROR"), err.path("message").asText("HTTP " + r.statusCode()));
        }
        return body;
    }

    public static class BridgeException extends Exception {
        public final String code;
        public BridgeException(String code, String message) { super(code + ": " + message); this.code = code; }
    }
}
