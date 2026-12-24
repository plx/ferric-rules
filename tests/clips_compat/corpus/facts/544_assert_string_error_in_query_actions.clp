(deftemplate part (slot id))
(deffacts parts (part (id 1)))
(defrule stopped
   (go)
   =>
   (printout t "before" crlf)
   (assert-string "(total (do-for-all-facts ((?p part)) TRUE (assert (seen 1)) (nofun ?p) (assert (unseen 1))))")
   (printout t "after" crlf))
