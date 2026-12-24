; A funcall with a wrong argument count for a deffunction is a notice.
(deffunction one (?x) ?x)
(deffunction some (?x $?rest) (create$ ?x ?rest))
(defrule r =>
  (printout t (funcall one 1 2) crlf)
  (printout t (funcall some) crlf)
  (printout t (funcall some 1) (funcall some 1 2 3) (funcall one 1) crlf))
