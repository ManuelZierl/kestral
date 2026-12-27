export const APP_DATA_CHANGED_TOPIC = "app-data-changed";
export const FILE_BROKER_APP_ID = "com.ma-zierl.host.file-broker";

export const TIME_UNITS = [
  { seconds: 1, name: "second" },
  { seconds: 60, name: "minute" },
  { seconds: 3600, name: "hour" },
  { seconds: 86400, name: "day" },
  { seconds: 604800, name: "week" },
] as const;
