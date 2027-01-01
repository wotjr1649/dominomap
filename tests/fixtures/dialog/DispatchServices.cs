using System.Windows.Forms;

namespace Dispatch
{
    public enum Channel { Express }
    public enum NoticeKind { Arrival }

    public class Carrier
    {
        private int lastSentId;
        private Channel lastChannel;

        public bool TryAccept(int id)
        {
            return id > 0;
        }

        public void Send(int id, Channel channel)
        {
            this.lastSentId = id;
            this.lastChannel = channel;
        }
    }

    public class NoticeForm : Form
    {
        private readonly ArrivalBoard board = new ArrivalBoard();

        protected void NotifyArrival(int id)
        {
            board.Receive(id, NoticeKind.Arrival);
        }
    }

    public class ArrivalBoard
    {
        private int currentId;
        private NoticeKind currentNotice;

        public void Receive(int id, NoticeKind notice)
        {
            this.currentId = id;
            this.currentNotice = notice;
        }
    }
}
