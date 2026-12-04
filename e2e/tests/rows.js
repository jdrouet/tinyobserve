export function measureRows(list) {
  return list.evaluate((ol) => ({
    page: document.documentElement.scrollWidth <= innerWidth,
    rows: [...ol.querySelectorAll("summary")].map((summary) => {
      const time = summary.querySelector("time");
      const msg = summary.querySelector(".msg");
      return {
        time: [time.getBoundingClientRect().width, time.scrollWidth - time.clientWidth],
        font: parseFloat(getComputedStyle(summary).fontSize),
        svc: summary.querySelector(".svc").getBoundingClientRect().width,
        height: summary.getBoundingClientRect().height,
        lines: msg.getBoundingClientRect().height / parseFloat(getComputedStyle(msg).lineHeight),
      };
    }),
  }));
}
