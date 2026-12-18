package io.aintegra.camel;

import java.io.File;
import org.apache.camel.main.Main;

/**
 * Loads a deployment bundle (the YAML-DSL routes + manifest.json exported by the AIntegra server) and runs it.
 * Usage: java -jar aintegra-camel-runtime.jar <bundle dir>   (env: AINTEGRA_URL, AINTEGRA_API_TOKEN, PORT)
 */
public class Runtime {
    public static void main(String[] args) throws Exception {
        File dir = new File(args.length > 0 ? args[0] : "bundle");
        File manifest = new File(dir, "manifest.json");
        if (manifest.exists()) Manifest.load(manifest);
        Main main = new Main();
        LoopAggregation.bindAll(main::bind);
        main.configure().withRoutesIncludePattern("file:" + dir.getAbsolutePath() + "/*.yaml");
        main.addInitialProperty("camel.server.enabled", "true");
        main.addInitialProperty("camel.server.port", System.getenv().getOrDefault("PORT", "8081"));
        main.run();
    }
}
