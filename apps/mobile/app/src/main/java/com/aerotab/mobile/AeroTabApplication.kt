package com.aerotab.mobile

import android.app.Application
import com.aerotab.mobile.data.AppGraph

class AeroTabApplication : Application() {
    val graph: AppGraph by lazy { AppGraph(this) }
}
