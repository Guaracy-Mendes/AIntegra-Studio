package io.aintegra.camel;

import com.fasterxml.jackson.databind.JsonNode;
import io.grpc.CallOptions;
import io.grpc.ManagedChannel;
import io.grpc.Metadata;
import io.grpc.MethodDescriptor;
import io.grpc.Status;
import io.grpc.StatusRuntimeException;
import io.grpc.netty.shaded.io.grpc.netty.NettyChannelBuilder;
import io.grpc.stub.ClientCalls;
import io.grpc.stub.MetadataUtils;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.TimeUnit;

/**
 * gRPC client of the Rust server's {@code aintegra.Bridge/Execute} (see {@code crates/aintegra-api/src/grpc.rs}).
 * The two protobuf messages have only string fields, so they are encoded by hand and no code generation is needed.
 */
public class GrpcBridge {
    record Reply(String body, String errorCode, String errorMessage) {}

    private static final MethodDescriptor<String[], Reply> EXECUTE = MethodDescriptor.<String[], Reply>newBuilder()
        .setType(MethodDescriptor.MethodType.UNARY).setFullMethodName("aintegra.Bridge/Execute")
        .setRequestMarshaller(new MethodDescriptor.Marshaller<String[]>() {
            public InputStream stream(String[] m) {
                ByteArrayOutputStream o = new ByteArrayOutputStream();
                writeString(o, 1, m[0]); writeString(o, 2, m[1]);
                return new ByteArrayInputStream(o.toByteArray());
            }
            public String[] parse(InputStream in) { throw new UnsupportedOperationException(); }
        })
        .setResponseMarshaller(new MethodDescriptor.Marshaller<Reply>() {
            public InputStream stream(Reply r) { throw new UnsupportedOperationException(); }
            public Reply parse(InputStream in) {
                try {
                    byte[] b = in.readAllBytes();
                    String[] f = {"", "", ""};
                    int i = 0;
                    while (i < b.length) {
                        int tag = b[i++] & 0xff; int len = 0, shift = 0;
                        while (true) { int c = b[i++] & 0xff; len |= (c & 0x7f) << shift; if ((c & 0x80) == 0) break; shift += 7; }
                        if ((tag & 7) != 2) throw new IllegalStateException("unexpected wire type");
                        int n = (tag >> 3) - 1;
                        if (n >= 0 && n < 3) f[n] = new String(b, i, len, StandardCharsets.UTF_8);
                        i += len;
                    }
                    return new Reply(f[0], f[1], f[2]);
                } catch (java.io.IOException e) { throw new IllegalStateException(e); }
            }
        }).build();

    private static void writeString(ByteArrayOutputStream o, int field, String s) {
        byte[] v = s.getBytes(StandardCharsets.UTF_8);
        o.write(field << 3 | 2);
        int n = v.length;
        while (n >= 0x80) { o.write((n & 0x7f) | 0x80); n >>>= 7; }
        o.write(n);
        o.write(v, 0, v.length);
    }

    private final ManagedChannel channel;
    private final String token;

    /** @param target {@code host:port} of the gRPC bridge (plaintext; put it on a trusted network or behind a mesh) */
    public GrpcBridge(String target, String token) {
        this.channel = NettyChannelBuilder.forTarget(target).usePlaintext().maxInboundMessageSize(64 << 20).build();
        this.token = token;
    }

    public JsonNode execute(String agentType, JsonNode request, long timeoutMs) throws Exception {
        io.grpc.Channel ch = channel;
        if (token != null && !token.isEmpty()) {
            Metadata h = new Metadata();
            h.put(Metadata.Key.of("authorization", Metadata.ASCII_STRING_MARSHALLER), "Bearer " + token);
            ch = io.grpc.ClientInterceptors.intercept(ch, MetadataUtils.newAttachHeadersInterceptor(h));
        }
        Reply r;
        try {
            r = ClientCalls.blockingUnaryCall(ch, EXECUTE, CallOptions.DEFAULT.withDeadlineAfter(timeoutMs, TimeUnit.MILLISECONDS), new String[]{agentType, Bridge.JSON.writeValueAsString(request)});
        } catch (StatusRuntimeException e) {
            Status.Code c = e.getStatus().getCode();
            // transport trouble is retryable; the producer retries UPSTREAM_ERROR / TIMEOUT
            String code = c == Status.Code.DEADLINE_EXCEEDED ? "TIMEOUT" : c == Status.Code.UNAVAILABLE ? "UPSTREAM_ERROR" : "BRIDGE_ERROR";
            throw new Bridge.BridgeException(code, e.getStatus().getDescription() != null ? e.getStatus().getDescription() : c.name());
        }
        if (!r.errorCode().isEmpty()) throw new Bridge.BridgeException(r.errorCode(), r.errorMessage());
        return Bridge.JSON.readTree(r.body());
    }
}
