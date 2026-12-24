; A retracted fact is still copied: its address keeps naming the old slot values.
(deftemplate item (slot n) (multislot m))
(deffacts seed (item (n 1) (m a b)) (item (n 10) (m c)) (go 1) (go 2))
(defrule twice
  ?g <- (go 1)
  ?f <- (item (n 1))
  =>
  (retract ?g)
  (bind ?a (modify ?f (n 2)))
  (bind ?b (modify ?f (n 3)))
  (bind ?c (modify ?f (n 3)))
  (bind ?d (duplicate ?f))
  (bind ?e (modify ?f))
  (printout t ?a " " ?b " " ?c " " ?d " " ?e " " (fact-existp ?f) crlf))
(defrule retracted
  ?g <- (go 2)
  ?f <- (item (n 10))
  =>
  (retract ?g ?f)
  (printout t (modify ?f (n (+ 1 10))) " " (duplicate ?f (m)) crlf))
(defrule show
  (declare (salience -10))
  ?f <- (item (n ?n) (m $?m))
  =>
  (printout t ?f " " ?n " " ?m crlf))
