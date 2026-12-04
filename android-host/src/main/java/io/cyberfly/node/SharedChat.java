package io.cyberfly.node;

import com.google.mlkit.genai.common.FeatureStatus;
import com.google.mlkit.genai.prompt.Generation;
import com.google.mlkit.genai.prompt.java.GenerativeModelFutures;
import java.util.concurrent.TimeUnit;

/** Called on Waft's blocking worker. A null prompt checks installed availability only. */
public final class SharedChat {
    public static String request(String prompt) throws Exception {
        GenerativeModelFutures model = GenerativeModelFutures.from(Generation.INSTANCE.getClient());
        if (model.checkStatus().get(12, TimeUnit.SECONDS) != FeatureStatus.AVAILABLE) return "";
        if (prompt == null) return "Android AICore";
        return model.generateContent(prompt).get(120, TimeUnit.SECONDS).getCandidates().get(0).getText();
    }
}
