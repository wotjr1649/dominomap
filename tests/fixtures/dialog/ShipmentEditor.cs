using System;
using System.Data;
using System.Windows.Forms;

namespace Dispatch
{
    public class ShipmentEditor : NoticeForm
    {
        private readonly Button accept = new Button();
        private readonly Button send = new Button();
        private readonly Button arrival = new Button();
        private readonly Button change = new Button();
        private readonly Carrier carrier = new Carrier();
        private readonly ShipmentAdapter adapter = new ShipmentAdapter();
        private int shipmentId;
        private object memo;
        private ShipmentState state;
        public int SavedId { get; private set; }

        public ShipmentEditor(int id, object note)
        {
            ApplyValues(id, note);
            this.accept.Text = "승인 후 저장";
            this.accept.Click += Accept_Click;
            this.send.Text = "저장 후 전송";
            this.send.Click += Send_Click;
            this.arrival.Text = "도착 알림";
            this.arrival.Click += Arrival_Click;
            this.change.Text = "상태 변경";
            this.change.Click += Change_Click;
        }

        private void ApplyValues(int id, object note)
        {
            this.shipmentId = id;
            this.memo = note;
        }

        private void Accept_Click(object sender, EventArgs e)
        {
            if (carrier.TryAccept(shipmentId))
            {
                Persist(shipmentId, memo);
            }
        }

        private void Send_Click(object sender, EventArgs e)
        {
            if (!Persist(shipmentId, memo))
            {
                return;
            }

            carrier.Send(shipmentId, Channel.Express);
            SavedId = shipmentId;
            DialogResult = DialogResult.OK;
        }

        private bool Persist(int id, object note)
        {
            var rows = new DataTable();
            rows.Columns.Add("ShipmentId", typeof(int));
            rows.Columns.Add("Memo", typeof(string));
            rows.Rows.Add(id, note);
            return adapter.Update(rows) > 0;
        }

        private void Arrival_Click(object sender, EventArgs e)
        {
            NotifyArrival(shipmentId);
        }

        private void Change_Click(object sender, EventArgs e)
        {
            this.state = ShipmentState.Arrived;
        }
    }

    public enum ShipmentState { Arrived }
}
