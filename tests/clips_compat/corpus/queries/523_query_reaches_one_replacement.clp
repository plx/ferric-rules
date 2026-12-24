; The query goes on to the fact that followed the visited one when that was
; retracted, and from there to the facts asserted since.
(deftemplate t (slot n))
(deffacts d (t (n 1)) (t (n 9)))
(defrule r =>
   (do-for-all-facts ((?f t)) (< ?f:n 4)
      (printout t ?f:n " ")
      (modify ?f (n (+ ?f:n 1))))
   (printout t crlf)
   (do-for-all-facts ((?f t)) TRUE (printout t ?f:n " "))
   (printout t crlf))
