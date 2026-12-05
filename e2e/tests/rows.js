// texts holds one [service, body] pair per row, in order.
export async function measureRows(list, texts) {
  const handles = await Promise.all(
    texts.map(([service, body], i) => {
      const item = list.getByRole("listitem").nth(i);
      // An expanded row repeats the body in its details; the summary comes first.
      const parts = [item.getByRole("time"), item.getByText(service, { exact: true }), item.getByText(body, { exact: true })];
      return Promise.all(parts.map((part) => part.first().elementHandle()));
    }),
  );
  return await list.evaluate(
    (_, rows) => ({
      page: document.documentElement.scrollWidth <= innerWidth,
      rows: rows.map(([time, svc, msg]) => {
        // The row summary is the nearest element holding time, service and message.
        let summary = time.parentElement;
        while (!summary.contains(svc) || !summary.contains(msg)) summary = summary.parentElement;
        return {
          time: [time.getBoundingClientRect().width, time.scrollWidth - time.clientWidth],
          font: parseFloat(getComputedStyle(summary).fontSize),
          svc: svc.getBoundingClientRect().width,
          height: summary.getBoundingClientRect().height,
          lines: msg.getBoundingClientRect().height / parseFloat(getComputedStyle(msg).lineHeight),
        };
      }),
    }),
    handles,
  );
}
