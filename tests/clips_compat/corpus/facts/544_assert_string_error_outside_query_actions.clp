(deftemplate part (slot id))
(deffacts parts (part (id 1)))
(defrule refused
   (part (id ?))
   =>
   (printout t (assert-string "(t1 (any-factp ((?p part)) (nofun ?p)))") " after" crlf)
   (printout t (assert-string "(t2 (do-for-fact ((?p part)) (nofun ?p) (assert (unseen 1))))") " after" crlf)
   (printout t (assert-string "(t3 (find-all-facts ((?p (nofun))) TRUE))") " after" crlf)
   (printout t (assert-string "(t4 (progn$ (?p (create$ 1)) (nofun ?p)))") " after" crlf)
   (printout t (assert-string "(t5 (bind ?x (nofun)))") " after" crlf)
   (printout t (assert-string "(t6 (if TRUE then (create$ ?)))") " after" crlf)
   (printout t (assert-string "(t7 (while ? do))") " after" crlf)
   (printout t (assert-string "(t8 (do-for-fact ((?p part)) TRUE (create$ ?p:id 2)))") crlf))
(defrule asserted (t8 $?values) => (printout t "t8 " ?values crlf))
