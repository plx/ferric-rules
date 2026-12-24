; The rules that start with a negation match once, after the initializers.
(defrule none (not (blocker ?)) => (printout t "none" crlf))
(defrule none-equal (not (blocker ?x&:(> ?x 5))) => (printout t "none above 5" crlf))
(defrule no-pair (not (and (blocker ?x) (other ?x))) => (printout t "no pair" crlf))
(defrule some (exists (blocker ?)) => (printout t "some" crlf))
(defglobal ?*count* =
  (progn
    (bind ?first (assert (blocker 1)))
    (bind ?other (assert (other 1)))
    (bind ?second (assert (blocker 9)))
    (retract ?first ?second)
    (length$ (find-all-facts ((?f blocker)) TRUE))))
(defrule count (initial-fact) => (printout t "count " ?*count* crlf))
