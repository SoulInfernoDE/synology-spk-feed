// DSM desktop integration: opens the SPK Feed web interface in a DSM window.
Ext.namespace("SYNO.SDS.SPKFeed");

Ext.define("SYNO.SDS.SPKFeed.Application", {
  extend: "SYNO.SDS.AppInstance",
  appWindowName: "SYNO.SDS.SPKFeed.MainWindow",
  constructor: function () {
    this.callParent(arguments);
  }
});

Ext.define("SYNO.SDS.SPKFeed.MainWindow", {
  extend: "SYNO.SDS.AppWindow",
  constructor: function (config) {
    this.appInstance = config.appInstance;
    // jsBaseURL is the package's UI folder, webman/3rdparty/<package name>.
    var base = (this.jsConfig && this.jsConfig.jsBaseURL) || "webman/3rdparty/SPKFeed";
    SYNO.SDS.SPKFeed.MainWindow.superclass.constructor.call(this, Ext.apply({
      layout: "fit",
      resizable: true,
      cls: "syno-app-win",
      maximizable: true,
      minimizable: true,
      width: 980,
      height: 700,
      // The timestamp keeps the browser from showing a cached page after updates.
      html: '<iframe src="' + base + '/index.html?v=' + Date.now() +
        '" style="width:100%;height:100%;border:none;margin:0" title="SPK Feed"></iframe>'
    }, config));
  },
  onClose: function () {
    SYNO.SDS.SPKFeed.MainWindow.superclass.onClose.apply(this, arguments);
    this.doClose();
    return true;
  }
});
