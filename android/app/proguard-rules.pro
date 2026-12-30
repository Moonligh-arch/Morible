# Keep kotlinx.serialization runtime descriptors
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.SerializationKt

-keepclassmembers class kotlinx.serialization.json.** {
    *** Companion;
}
-keepclasseswithmembers class kotlinx.serialization.json.** {
    kotlinx.serialization.KSerializer serializer(...);
}
-keep,includedescriptorclasses class com.shina.morible.**$$serializer { *; }
-keepclassmembers class com.shina.morible.** {
    *** Companion;
}
-keepclasseswithmembers class com.shina.morible.** {
    kotlinx.serialization.KSerializer serializer(...);
}

# Media3 & OkHttp safety
-dontwarn okhttp3.**
-dontwarn okio.**
-keep class androidx.media3.** { *; }
