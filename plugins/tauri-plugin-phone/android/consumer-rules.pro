# The service is started by the system from the manifest, and the plugin and
# its argument/result classes are reached through reflection (Tauri, Jackson).
-keep class com.flarellm.desk.phone.** { *; }
